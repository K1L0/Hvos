//! Memory management for hvos.
//!
//! Pure, host-testable logic. The frame allocator is a bitmap-backed
//! physical-frame allocator that can be exercised by unit tests on the host
//! and built `no_std` for the kernel.

#![no_std]

extern crate alloc;

pub mod frame_alloc;
