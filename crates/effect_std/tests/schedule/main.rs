//! Behavior of `Schedule`, `retry`/`repeat`, cron expressions, and random draws, through
//! `effect_std`'s public API. Time comes from a manual clock provided through the context, never
//! from the wall clock.

mod combinators;
mod constructors;
mod cron;
mod random;
mod repetition;
mod support;
