//! The C library shim of the Rattle build (`rattle/shims/libc`) against the `libc` crate it
//! stands in for there: the same constants on x86-64 Linux, the one target of that build, and the
//! values of that target's headers on any machine.

#[path = "../../../rattle/shims/libc/src/lib.rs"]
mod mine;

#[test]
fn the_values_are_those_of_x86_64_linux() {
    assert_eq!(mine::O_NOFOLLOW, 0o400_000);
    assert_eq!(mine::O_NONBLOCK, 0o4000);
    assert_eq!(mine::EIO, 5);
    assert_eq!(mine::ENXIO, 6);
    assert_eq!(mine::ELOOP, 40);
    assert_eq!(mine::SIGKILL, 9);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn the_values_are_the_crates() {
    let pairs: [(i32, libc::c_int); 6] = [
        (mine::O_NOFOLLOW, libc::O_NOFOLLOW),
        (mine::O_NONBLOCK, libc::O_NONBLOCK),
        (mine::EIO, libc::EIO),
        (mine::ENXIO, libc::ENXIO),
        (mine::ELOOP, libc::ELOOP),
        (mine::SIGKILL, libc::SIGKILL),
    ];
    for (ours, theirs) in pairs {
        assert_eq!(ours, theirs);
    }
}
