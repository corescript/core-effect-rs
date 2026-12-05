---
core_effect: major
---

# Expose the aligned Rust API and runnable cart example

The facade re-exports Effectful, trait services, scope markers, and Worker. Runtime types under rt no longer carry Raw prefixes. Run the checked-in cart example to exercise scoped layers, retries, interruption cleanup, and worker FIFO ordering.
