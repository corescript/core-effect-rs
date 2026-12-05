---
effect_testing: major
---

# Run deterministic tests with FIFO scheduling and advance virtual time

TestExecutor uses the runtime FIFO queue. Rename TestClock::adjust to advance and sleepers to pending_sleepers. Test services gain standalone layer helpers and synchronous random feeding.
