//! Decoders for file formats the desktop opens: DEFLATE/zlib, PNG and baseline JPEG.
//! Both work in caller-provided buffers, so they need no allocator.
pub mod inflate;
pub mod jpeg;
pub mod png;
