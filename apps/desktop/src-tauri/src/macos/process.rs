//! `kill(pid, 0)` and own pid.
pub fn pid_alive(pid: u32) -> bool {
    todo!()
}
pub fn own_pid() -> u32 {
    std::process::id()
}
