//! S1h: fail-closed config reading, proxy and resolver hardening (#973,
//! design 11.7). No network, no real `~/.ssh` or git config.

use super::*;

// --- 12.1 getpwuid_r ---

#[test]
fn passwd_home_grows_its_buffer_on_erange_and_stops_at_the_cap() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let wide = home_of(uid, PW_MAX, PW_MAX).expect("the user has a passwd entry");
    assert!(wide.is_absolute(), "{wide:?}");
    assert_eq!(home_of(uid, 1, PW_MAX), Some(wide), "ERANGE retries");
    assert_eq!(home_of(uid, 1, 1), None, "a buffer that cannot grow fails");
    assert_eq!(passwd_home(), home_of(uid, PW_START, PW_MAX));
    assert_eq!(home_of(libc::uid_t::MAX - 1, PW_START, PW_MAX), None);
}
