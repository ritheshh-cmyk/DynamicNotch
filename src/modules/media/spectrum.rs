//! Optional app-only loopback. Never fall back to a desktop endpoint.
//! Only three band levels cross the worker boundary. No PCM queue or files.
use std::mem::{size_of, ManuallyDrop};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use windows::core::{implement, Interface, Ref, HRESULT};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, BLOB, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VT_BLOB;

const VALID: u32 = 1 << 24;
const RATE: u32 = 44100;

pub(super) struct Spectrum {
    pub pid: u32,
    values: Arc<AtomicU32>,
    // Dropping the only sender wakes the worker even if playback has stopped.
    _stop: mpsc::Sender<()>,
}

impl Spectrum {
    pub fn start(pid: u32) -> Self {
        let (stop, rx) = mpsc::channel();
        let values = Arc::new(AtomicU32::new(0));
        let output = values.clone();
        if pid != 0 {
            let _ = std::thread::Builder::new().name("music-bands".into()).spawn(move || unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                    let _ = run(pid, &rx, &output);
                    output.store(0, Ordering::Relaxed);
                    CoUninitialize();
                }
            });
        }
        Self { pid, values, _stop: stop }
    }

    pub fn levels(&self) -> Option<[f32; 3]> {
        let data = self.values.load(Ordering::Relaxed);
        (data & VALID != 0).then(|| [0, 8, 16].map(|shift| ((data >> shift) & 255) as f32 / 255.))
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Complete(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Complete_Impl {
    fn ActivateCompleted(&self, _: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

unsafe fn run(pid: u32, stop: &mpsc::Receiver<()>, output: &AtomicU32) -> Option<()> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // The activation blob borrows params. Do not PropVariantClear this stack storage.
    let blob = BLOB {
        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        pBlobData: std::ptr::from_mut(&mut params).cast(),
    };
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 { blob },
                ..Default::default()
            }),
        },
    });
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Complete(tx).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&*variant),
        &handler,
    )
    .ok()?;
    rx.recv_timeout(Duration::from_secs(3)).ok()?;
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return None;
    }
    let mut status = HRESULT::default();
    let mut object = None;
    op.GetActivateResult(&mut status, &mut object).ok()?;
    status.ok().ok()?;
    let client: IAudioClient = object?.cast().ok()?;
    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            1_000_000,
            0,
            &fmt,
            None,
        )
        .ok()?;
    let capture: IAudioCaptureClient = client.GetService().ok()?;
    client.Start().ok()?;
    if std::env::var_os("DN_DEBUG").is_some() {
        crate::log!("media: spectrum active");
    }
    let mut bands = Bands::default();
    while matches!(stop.recv_timeout(Duration::from_millis(40)), Err(mpsc::RecvTimeoutError::Timeout)) {
        for _ in 0..16 {
            if capture.GetNextPacketSize().ok()? == 0 {
                break;
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).ok()?;
            if frames == 0 {
                break;
            }
            if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                bands = Bands::default();
            }
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && !data.is_null() {
                // Shared PCM16 stereo. Consume the borrowed packet before ReleaseBuffer.
                for frame in std::slice::from_raw_parts(data, frames as usize * 4).as_chunks::<4>().0 {
                    let left = i16::from_le_bytes([frame[0], frame[1]]);
                    let right = i16::from_le_bytes([frame[2], frame[3]]);
                    bands.push((f32::from(left) + f32::from(right)) / 65536.);
                }
            }
            capture.ReleaseBuffer(frames).ok()?;
        }
        output.store(bands.finish(), Ordering::Relaxed);
    }
    let _ = client.Stop();
    if std::env::var_os("DN_DEBUG").is_some() {
        crate::log!("media: spectrum stopped");
    }
    Some(())
}

#[derive(Default)]
struct Bands {
    low: f32,
    upper: f32,
    energy: [f32; 3],
    peak: [f32; 3],
    count: u32,
}

impl Bands {
    fn push(&mut self, sample: f32) {
        // Single-pole crossovers near 250 Hz and 2.5 kHz at 44.1 kHz.
        self.low += 0.035 * (sample - self.low);
        self.upper += 0.30 * (sample - self.upper);
        for (sum, x) in self.energy.iter_mut().zip([self.low, self.upper - self.low, sample - self.upper]) {
            *sum += x * x;
        }
        self.count += 1;
    }

    fn finish(&mut self) -> u32 {
        let mut out = VALID;
        for i in 0..3 {
            let level = (self.energy[i] / self.count.max(1) as f32).sqrt().sqrt() * 2.;
            self.peak[i] = level.min(1.).max(self.peak[i] * 0.76);
            out |= ((self.peak[i] * 255.).round() as u32) << (8 * i);
        }
        self.energy = [0.; 3];
        self.count = 0;
        out
    }
}

#[test]
fn crossover_separates_bands_and_silence_decays() {
    for (i, hz) in [72., 840., 8600.].into_iter().enumerate() {
        let mut bands = Bands::default();
        for n in 0..4410 {
            bands.push((std::f32::consts::TAU * n as f32 * hz / RATE as f32).sin() * 0.08);
        }
        let packet = bands.finish();
        assert_eq!(packet & VALID, VALID);
        let values = packet.to_le_bytes();
        assert_eq!(values[i], *values[..3].iter().max().unwrap());
        for _ in 0..26 {
            bands.finish();
        }
        assert_eq!(bands.finish(), VALID);
    }
}
