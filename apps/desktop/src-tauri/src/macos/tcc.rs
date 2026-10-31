//! TCC preflight/request: AVCaptureDevice (microphone), CGPreflight/RequestScreenCaptureAccess, AXIsProcessTrusted.
use crate::platform_api::MicStatus;

pub fn microphone_status() -> MicStatus {
    todo!()
}
pub fn request_microphone(cb: impl FnOnce(bool) + Send + 'static) {
    todo!()
}
pub fn screen_recording_granted() -> bool {
    todo!()
}
pub fn request_screen_recording() -> bool {
    todo!()
}
pub fn accessibility_trusted() -> bool {
    todo!()
}
pub fn request_accessibility() -> bool {
    todo!()
}
