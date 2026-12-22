//! `/bin/poly-foreign-bridged`: Poly's foreign-desktop Wayland bridge daemon
//! as a native program. Its code is the `poly-foreign-bridged` crate.

#![no_std]
#![no_main]

poly_rt::entry!(poly_foreign_bridged::main);
