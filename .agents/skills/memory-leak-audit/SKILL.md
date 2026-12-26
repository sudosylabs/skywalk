---
name: memory-leak-audit
description: "Find and prove leaks: subscriptions, tasks, timers, entities, native channels, workers or queues that outlive their owner, and memory that grows with repeated work. Use when memory or handle counts grow, when something keeps running after its view, session or service closed, or when reviewing teardown."
---

# Resource and Leak Audit

## Workbench owners

A view keeps the `Subscription`s and `Task`s it starts in its own fields, so they end with it; a `.detach()` is deliberate and the detached work goes back to the view only through a `WeakEntity`. A closure a control keeps captures a weak handle, never a strong `Entity` of the view that renders it, or the view keeps itself alive. Views created repeatedly (pages, tabs) have a replacement or release policy (`Home::view` caches one per page; closing a tab drops its view), not an accumulation until exit. Timers, file watchers and child processes count as resources too.

## Rust/native owners

Trace every handle/subscription map from creation through explicit release, owner loss, revocation, replacement and shutdown. Binary channels and native encoders/processes need failure cleanup as well as successful close. Workers observe cancellation during blocked I/O/backpressure; a stopped parent cannot leave a worker alive by accident.

Avoid Arc cycles; bound queues, histories and caches by their documented policy. Intentional detached work follows its lifecycle contract (`async-cancellation`) rather than being called a leak merely because a transport ended.

## Proof

Identify the retaining/owning path and reproduce growth or non-retirement. Use repeated create/use/close cycles with listener/handle/process counts or comparable heap/native measurements. A heap snapshot cannot prove a native allocation is gone; choose evidence at the owning layer.

Fix the owner rather than clearing symptoms on timers. Re-run the same scenario after the fix plus covering behavior checks (`unit-tests`). Report unmeasured suspicions separately from demonstrated leaks.

## Measuring growth

For memory that grows with repeated work, keep the state, cycle count and environment the same and measure before and after the scenario: process resident memory over many cycles, an allocation profiler (Instruments on macOS, heaptrack on Linux), or a count of the owner's entries. A fix compares the same sequence before and after the change. Follow the retaining path to its root (a map, a subscription, a closure, a cycle of `Rc`/`Arc`): that owner is what should release it. A count alone, or one live object, is not a leak; account for caches bounded on purpose.
