---
effect_macros: major
---

# Support trait services and derive function and service identifiers

Use #[layer] in place of #[environment]. Bare #[service] accepts trait, struct, and enum declarations and derives a module-qualified identifier. Bare #[effect_fn] derives a span; no_span disables it. Trait services use dyn Trait throughout layer and provision macros.
