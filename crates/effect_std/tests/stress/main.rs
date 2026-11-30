//! Multi-threaded stress: cancellation storms, contended fiber supervision, and concurrent
//! managed-runtime use. Each test checks an invariant that must hold under every interleaving.

mod cancellation;
mod runtime;
mod supervision;
