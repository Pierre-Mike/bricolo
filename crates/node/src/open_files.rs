//! The node's open-file limit. launchd starts agents with a soft limit of
//! 256, which plugins, sockets and child processes together can reach.

use std::io;

/// Well above what a node uses. A lower hard limit wins.
const WANTED: libc::rlim_t = 8192;

/// The soft limit to set, or `None` when the current one is high enough.
fn target(soft: libc::rlim_t, hard: libc::rlim_t) -> Option<libc::rlim_t> {
    let wanted = WANTED.min(hard);
    (soft < wanted).then_some(wanted)
}

/// Raises the soft limit and returns the one now in force. Programs the
/// node starts inherit it.
pub fn raise_limit() -> io::Result<libc::rlim_t> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if let Some(soft) = target(limit.rlim_cur, limit.rlim_max) {
        limit.rlim_cur = soft;
        // SAFETY: `limit` is a valid rlimit, and the call only reads it.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(limit.rlim_cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raises_a_low_limit_up_to_the_hard_one() {
        assert_eq!(target(256, libc::RLIM_INFINITY), Some(WANTED));
        assert_eq!(target(256, 4096), Some(4096));
    }

    #[test]
    fn never_lowers_a_limit() {
        assert_eq!(target(WANTED, libc::RLIM_INFINITY), None);
        assert_eq!(target(65536, libc::RLIM_INFINITY), None);
        assert_eq!(target(1024, 1024), None);
    }

    #[test]
    fn the_raised_limit_is_in_force() {
        let raised = raise_limit().unwrap();
        assert_eq!(raise_limit().unwrap(), raised);
    }
}
