//! Constants of the C library on x86-64 Linux: the part of the `libc` crate's interface that
//! SwarmOps calls there, three error numbers and two flags of `open`.

/// The `open` flag that fails with `ELOOP` when the path's last component is a symbolic link.
pub const O_NOFOLLOW: i32 = 0o400_000;

/// The `open` flag that keeps the open and later reads and writes from blocking.
pub const O_NONBLOCK: i32 = 0o4000;

/// The error number of an input or output error.
pub const EIO: i32 = 5;

/// The error number of no such device or address.
pub const ENXIO: i32 = 6;

/// The error number of too many symbolic links met while resolving a path.
pub const ELOOP: i32 = 40;
