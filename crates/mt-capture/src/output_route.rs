//! Where system audio is playing: speakers (the microphone hears it) or headphones (it does not).
//!
//! Echo cancellation runs unless the route is known to be headphones (docs/ECHO-CANCELLATION.md). The probe reads
//! the default output device from CoreAudio; [`classify`] holds the rules and is plain data in, data out.

/// The kind of device system audio plays on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputRoute {
    /// Built-in speakers, a display, AirPlay: the microphone hears the output.
    Speakers,
    /// Wired or Bluetooth headphones: no echo reaches the microphone.
    Headphones,
    /// Could not tell (USB audio, virtual devices, not macOS).
    Unknown,
}

/// What CoreAudio says about an output device. Four-character codes are big-endian `u32`s, as in the headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputDevice {
    /// `kAudioDevicePropertyTransportType`.
    pub transport: u32,
    /// `kAudioDevicePropertyDataSource` of the output scope (Intel Macs: `ispk` or `hdpn` on the one built-in device).
    pub data_source: Option<u32>,
    /// `kAudioDevicePropertyDeviceUID` (Apple silicon: `BuiltInSpeakerDevice` / `BuiltInHeadphoneOutputDevice`).
    pub uid: String,
}

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const TRANSPORT_BUILT_IN: u32 = fourcc(b"bltn");
const TRANSPORT_BLUETOOTH: u32 = fourcc(b"blue");
const TRANSPORT_BLUETOOTH_LE: u32 = fourcc(b"blea");
const TRANSPORT_HDMI: u32 = fourcc(b"hdmi");
const TRANSPORT_DISPLAY_PORT: u32 = fourcc(b"dprt");
const TRANSPORT_AIRPLAY: u32 = fourcc(b"airp");
const TRANSPORT_THUNDERBOLT: u32 = fourcc(b"thun");
const SOURCE_HEADPHONES: u32 = fourcc(b"hdpn");

/// The rules. Only a confident "headphones" turns cancellation off, so everything unclear stays [`OutputRoute::Unknown`].
pub fn classify(device: &OutputDevice) -> OutputRoute {
    match device.transport {
        TRANSPORT_BUILT_IN => {
            let headphones = device.data_source == Some(SOURCE_HEADPHONES)
                || device.uid.to_ascii_lowercase().contains("headphone");
            if headphones {
                OutputRoute::Headphones
            } else {
                OutputRoute::Speakers
            }
        }
        // Bluetooth speakers exist, but they sit far from the laptop microphone far more rarely than earbuds sit in ears.
        TRANSPORT_BLUETOOTH | TRANSPORT_BLUETOOTH_LE => OutputRoute::Headphones,
        TRANSPORT_HDMI | TRANSPORT_DISPLAY_PORT | TRANSPORT_AIRPLAY | TRANSPORT_THUNDERBOLT => {
            OutputRoute::Speakers
        }
        _ => OutputRoute::Unknown,
    }
}

/// The route of the default output device right now. Cheap (a few CoreAudio property reads).
pub fn current() -> OutputRoute {
    #[cfg(target_os = "macos")]
    {
        macos::default_output_device()
            .map(|d| classify(&d))
            .unwrap_or(OutputRoute::Unknown)
    }
    #[cfg(not(target_os = "macos"))]
    {
        OutputRoute::Unknown
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
        AudioObjectPropertyScope, AudioObjectPropertySelector, kAudioDevicePropertyDataSource,
        kAudioDevicePropertyDeviceUID, kAudioDevicePropertyTransportType,
        kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    };
    use objc2_core_foundation::{CFRetained, CFString};

    use super::OutputDevice;

    /// Reads one fixed-size property; `None` when the object does not have it.
    fn read<T: Copy>(
        object: AudioObjectID,
        selector: AudioObjectPropertySelector,
        scope: AudioObjectPropertyScope,
        zero: T,
    ) -> Option<T> {
        let mut address = AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut value = zero;
        let mut size = size_of::<T>() as u32;
        // SAFETY: `address`, `size` and `value` are live locals; `size` is the size of `value`, which CoreAudio
        // fills with at most that many bytes of a plain-data property.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&mut address),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast::<c_void>(),
            )
        };
        (status == 0 && size as usize == size_of::<T>()).then_some(value)
    }

    pub(super) fn default_output_device() -> Option<OutputDevice> {
        let device: AudioObjectID = read(
            kAudioObjectSystemObject as AudioObjectID,
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
            0u32,
        )
        .filter(|id| *id != 0)?;
        let transport = read(
            device,
            kAudioDevicePropertyTransportType,
            kAudioObjectPropertyScopeGlobal,
            0u32,
        )
        .unwrap_or(0);
        let data_source = read(
            device,
            kAudioDevicePropertyDataSource,
            kAudioObjectPropertyScopeOutput,
            0u32,
        );
        let uid = read::<*const CFString>(
            device,
            kAudioDevicePropertyDeviceUID,
            kAudioObjectPropertyScopeGlobal,
            std::ptr::null(),
        )
        .and_then(|p| NonNull::new(p.cast_mut()))
        // SAFETY: CoreAudio returns the UID as a CFString the caller owns (+1), which CFRetained releases on drop.
        .map(|p| unsafe { CFRetained::from_raw(p) }.to_string())
        .unwrap_or_default();
        Some(OutputDevice {
            transport,
            data_source,
            uid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(transport: &[u8; 4], data_source: Option<&[u8; 4]>, uid: &str) -> OutputDevice {
        OutputDevice {
            transport: fourcc(transport),
            data_source: data_source.map(fourcc),
            uid: uid.to_owned(),
        }
    }

    #[test]
    fn built_in_speakers_and_displays_are_speakers() {
        for d in [
            device(b"bltn", None, "BuiltInSpeakerDevice"),
            device(b"bltn", Some(b"ispk"), "AppleHDAEngineOutput:1B,0,1,1:0"),
            device(b"hdmi", None, "AppleGFXHDAEngineOutputDP:0"),
            device(b"dprt", None, "Studio Display"),
            device(b"airp", None, "AirPlay"),
        ] {
            assert_eq!(classify(&d), OutputRoute::Speakers, "{d:?}");
        }
    }

    #[test]
    fn wired_and_bluetooth_headphones_are_headphones() {
        for d in [
            device(b"bltn", None, "BuiltInHeadphoneOutputDevice"),
            device(b"bltn", Some(b"hdpn"), "AppleHDAEngineOutput:1B,0,1,1:0"),
            device(b"blue", None, "AA-BB-CC-DD-EE-FF:output"),
            device(b"blea", None, "le-audio"),
        ] {
            assert_eq!(classify(&d), OutputRoute::Headphones, "{d:?}");
        }
    }

    #[test]
    fn everything_else_is_unknown() {
        for d in [
            device(b"usb ", None, "AppleUSBAudioEngine:Jabra"),
            device(b"virt", None, "BlackHole2ch_UID"),
            device(b"grup", None, "~:AMS2_Aggregate:0"),
            OutputDevice::default(),
        ] {
            assert_eq!(classify(&d), OutputRoute::Unknown, "{d:?}");
        }
    }
}
