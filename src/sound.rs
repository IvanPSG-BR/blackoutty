use std::fmt;
use std::io::{self, Write};

pub const EMBEDDED_WAV: &[u8] = include_bytes!("../assets/notice.wav");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundError {
    Unsupported,
    Embedded(String),
    Playback(String),
}

impl fmt::Display for SoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "áudio não suportado nesta plataforma"),
            Self::Embedded(message) => write!(f, "som embutido inválido: {message}"),
            Self::Playback(message) => write!(f, "falha ao reproduzir som: {message}"),
        }
    }
}

impl std::error::Error for SoundError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmData<'a> {
    pub samples: &'a [u8],
    pub sample_rate: u32,
}

pub fn parse_wav(wav: &[u8]) -> Result<PcmData<'_>, SoundError> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(SoundError::Embedded("cabeçalho RIFF/WAVE ausente".into()));
    }
    let mut offset = 12;
    let mut sample_rate = None;
    let mut data = None;
    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let size = u32::from_le_bytes(
            wav[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| SoundError::Embedded("tamanho de bloco inválido".into()))?,
        ) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .filter(|&end| end <= wav.len())
            .ok_or_else(|| SoundError::Embedded("bloco maior que o arquivo".into()))?;
        if id == b"fmt " && size >= 16 {
            let channels = u16::from_le_bytes([wav[start + 2], wav[start + 3]]);
            let rate = u32::from_le_bytes(
                wav[start + 4..start + 8]
                    .try_into()
                    .map_err(|_| SoundError::Embedded("taxa inválida".into()))?,
            );
            let bits = u16::from_le_bytes([wav[start + 14], wav[start + 15]]);
            if channels == 1 && bits == 16 {
                sample_rate = Some(rate);
            }
        } else if id == b"data" {
            data = Some(&wav[start..end]);
        }
        offset = end + (size % 2);
    }
    let sample_rate = sample_rate
        .ok_or_else(|| SoundError::Embedded("formato PCM mono 16 bits ausente".into()))?;
    let samples = data.ok_or_else(|| SoundError::Embedded("bloco data ausente".into()))?;
    if samples.is_empty() || samples.len() % 2 != 0 {
        return Err(SoundError::Embedded("amostras PCM inválidas".into()));
    }
    Ok(PcmData {
        samples,
        sample_rate,
    })
}

pub trait SoundPlayer: Send + Sync {
    fn play(&self, count: u8) -> Result<(), SoundError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSound;

impl SoundPlayer for SystemSound {
    fn play(&self, count: u8) -> Result<(), SoundError> {
        if count == 0 {
            return Ok(());
        }
        platform::play(count)
    }
}

pub fn write_bell(writer: &mut impl Write) -> io::Result<()> {
    writer.write_all(b"\x07")?;
    writer.flush()
}

pub fn terminal_bell() -> io::Result<()> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    write_bell(&mut lock)
}

pub fn play_with_bell_fallback(
    player: &dyn SoundPlayer,
    count: u8,
    bell_enabled: bool,
    bell_writer: &mut impl Write,
) -> Result<(), SoundError> {
    match player.play(count) {
        Ok(()) => Ok(()),
        Err(error) => {
            if bell_enabled {
                let _ = write_bell(bell_writer);
            }
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::ptr;

    use super::{EMBEDDED_WAV, SoundError, parse_wav};

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    type PcmOpen = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
    type PcmSetParams =
        unsafe extern "C" fn(*mut c_void, c_int, c_int, u32, u32, c_int, u32) -> c_int;
    type PcmWritei = unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> isize;
    type PcmDrain = unsafe extern "C" fn(*mut c_void) -> c_int;
    type PcmClose = unsafe extern "C" fn(*mut c_void) -> c_int;

    struct Library(*mut c_void);

    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                dlclose(self.0);
            }
        }
    }

    fn load_library() -> Result<Library, SoundError> {
        for name in [b"libasound.so.2\0".as_slice(), b"libasound.so\0".as_slice()] {
            let handle = unsafe { dlopen(name.as_ptr() as *const c_char, 2) };
            if !handle.is_null() {
                return Ok(Library(handle));
            }
        }
        Err(SoundError::Playback("libasound indisponível".into()))
    }

    fn symbol(handle: *mut c_void, name: &[u8]) -> Result<*mut c_void, SoundError> {
        let pointer = unsafe { dlsym(handle, name.as_ptr() as *const c_char) };
        if pointer.is_null() {
            return Err(SoundError::Playback(format!(
                "símbolo ALSA ausente: {}",
                String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
            )));
        }
        Ok(pointer)
    }

    pub fn play(count: u8) -> Result<(), SoundError> {
        let pcm_data = parse_wav(EMBEDDED_WAV)?;
        let library = load_library()?;
        let handle = library.0;
        let snd_pcm_open: PcmOpen =
            unsafe { std::mem::transmute(symbol(handle, b"snd_pcm_open\0")?) };
        let snd_pcm_set_params: PcmSetParams =
            unsafe { std::mem::transmute(symbol(handle, b"snd_pcm_set_params\0")?) };
        let snd_pcm_writei: PcmWritei =
            unsafe { std::mem::transmute(symbol(handle, b"snd_pcm_writei\0")?) };
        let snd_pcm_drain: PcmDrain =
            unsafe { std::mem::transmute(symbol(handle, b"snd_pcm_drain\0")?) };
        let snd_pcm_close: PcmClose =
            unsafe { std::mem::transmute(symbol(handle, b"snd_pcm_close\0")?) };

        let device = CString::new("default")
            .map_err(|_| SoundError::Playback("dispositivo ALSA inválido".into()))?;
        let mut pcm: *mut c_void = ptr::null_mut();
        let result = unsafe { snd_pcm_open(&mut pcm, device.as_ptr(), 0, 0) };
        if result < 0 || pcm.is_null() {
            return Err(SoundError::Playback(format!(
                "snd_pcm_open falhou: {result}"
            )));
        }

        let outcome = (|| -> Result<(), SoundError> {
            const FORMAT_S16_LE: c_int = 2;
            const ACCESS_RW_INTERLEAVED: c_int = 3;
            let result = unsafe {
                snd_pcm_set_params(
                    pcm,
                    FORMAT_S16_LE,
                    ACCESS_RW_INTERLEAVED,
                    1,
                    pcm_data.sample_rate,
                    1,
                    100_000,
                )
            };
            if result < 0 {
                return Err(SoundError::Playback(format!(
                    "snd_pcm_set_params falhou: {result}"
                )));
            }
            let total_frames = pcm_data.samples.len() / 2;
            for _ in 0..count {
                let mut offset = 0usize;
                while offset < total_frames {
                    let remaining = total_frames - offset;
                    let pointer =
                        unsafe { pcm_data.samples.as_ptr().add(offset * 2) as *const c_void };
                    let written = unsafe { snd_pcm_writei(pcm, pointer, remaining) };
                    if written <= 0 {
                        return Err(SoundError::Playback(format!(
                            "snd_pcm_writei falhou: {written}"
                        )));
                    }
                    offset += written as usize;
                }
            }
            let result = unsafe { snd_pcm_drain(pcm) };
            if result < 0 {
                return Err(SoundError::Playback(format!(
                    "snd_pcm_drain falhou: {result}"
                )));
            }
            Ok(())
        })();
        unsafe {
            snd_pcm_close(pcm);
        }
        outcome
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use super::{EMBEDDED_WAV, SoundError};

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundA(sound: *const i8, module: *mut c_void, flags: u32) -> i32;
    }

    pub fn play(count: u8) -> Result<(), SoundError> {
        const SND_MEMORY: u32 = 0x0004;
        const SND_SYNC: u32 = 0x0000;
        const SND_NODEFAULT: u32 = 0x0002;
        for _ in 0..count {
            let ok = unsafe {
                PlaySoundA(
                    EMBEDDED_WAV.as_ptr() as *const i8,
                    std::ptr::null_mut(),
                    SND_MEMORY | SND_SYNC | SND_NODEFAULT,
                )
            };
            if ok == 0 {
                return Err(SoundError::Playback("PlaySound falhou".into()));
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::SoundError;

    pub fn play(_count: u8) -> Result<(), SoundError> {
        Err(SoundError::Unsupported)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Mutex;

    use super::{SoundError, SoundPlayer};

    pub struct FakeSound {
        calls: Mutex<Vec<u8>>,
        fail: bool,
    }

    impl FakeSound {
        pub fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                fail: false,
            }
        }

        pub fn failing() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                fail: true,
            }
        }

        pub fn calls(&self) -> Vec<u8> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Default for FakeSound {
        fn default() -> Self {
            Self::new()
        }
    }

    impl SoundPlayer for FakeSound {
        fn play(&self, count: u8) -> Result<(), SoundError> {
            self.calls.lock().unwrap().push(count);
            if self.fail {
                Err(SoundError::Playback("falha simulada".into()))
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::testing::FakeSound;

    #[test]
    fn embedded_wav_is_valid_short_mono_sound() {
        let pcm = parse_wav(EMBEDDED_WAV).unwrap();
        assert_eq!(pcm.sample_rate, 44_100);
        assert!(!pcm.samples.is_empty());
        assert!(pcm.samples.len().is_multiple_of(2));
        assert!(pcm.samples.iter().any(|&byte| byte != 0));
        assert!(pcm.samples.len() / 2 < 44_100);
    }

    #[test]
    fn invalid_wav_is_rejected() {
        assert!(matches!(
            parse_wav(b"not a wav"),
            Err(SoundError::Embedded(_))
        ));
        let mut broken = EMBEDDED_WAV.to_vec();
        broken.truncate(20);
        assert!(parse_wav(&broken).is_err());
    }

    #[test]
    fn zero_count_and_bell_hooks_are_safe() {
        SystemSound.play(0).unwrap();
        let mut output = Vec::new();
        write_bell(&mut output).unwrap();
        assert_eq!(output, b"\x07");
    }

    #[test]
    fn fallback_bell_only_on_audio_failure_when_enabled() {
        let ok = FakeSound::new();
        let mut bell = Vec::new();
        play_with_bell_fallback(&ok, 1, true, &mut bell).unwrap();
        assert!(bell.is_empty());
        assert_eq!(ok.calls(), vec![1]);

        let failing = FakeSound::failing();
        let mut bell = Vec::new();
        assert!(play_with_bell_fallback(&failing, 3, true, &mut bell).is_err());
        assert_eq!(bell, b"\x07");

        let mut bell = Vec::new();
        assert!(play_with_bell_fallback(&failing, 3, false, &mut bell).is_err());
        assert!(bell.is_empty());
        assert_eq!(failing.calls(), vec![3, 3]);
    }
}
