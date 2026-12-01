//! Decoders for file formats the desktop opens: DEFLATE/zlib and PNG.
//! Both work in caller-provided buffers, so they need no allocator.
pub mod inflate;
pub mod png;
