---
name: component
description: "Specify a substantial new service, feature or crate before building it: purpose, owner, contracts, lifecycle, presentation and verification. Use when asked to design or spec a component, or when a request's boundaries or owner are unclear before implementing it."
---

# Component Design

For a substantial new component or an unclear boundary, write the design before the code. Read the request and the analogous reference implementation first (Zed for GPUI, VS Code's workbench for workbench behaviour); placement follows `crates/AGENTS.md`, and how the workbench is written follows `workbench`.

## What the design answers

- **Purpose and scope:** the capability people get, the state and operations it owns, its neighbours, and whether it is a global default, a per-device override or a runtime action.
- **Owner and shape:** the crate, the owning Rust types or entities, what each is given, where it is created (a `Global`, a view's field), and the dependency direction. Reaching the engine names the facade (`vnilink-app`) call or event it uses.
- **Contracts:** inputs and outputs, effects, permissions, persistence and how a write is read back, error categories (`error-doc-voice`).
- **Lifecycle:** start, replacement, cancellation, failure and disposal (`async-cancellation`, `memory-leak-audit`).
- **Presentation:** states (loading, empty, error, unavailable), keyboard and accessibility, themes and layout (`design-philosophy`).
- **Verification:** the tests that prove it and the environments it needs (`unit-tests`, `cross-platform-validation`).

State the assumptions and open decisions that change the implementation, and settle them with the user rather than guessing in code. A missing foundation (a service, a control, a facade call) is a named part of the scope.

## Deliver what was asked

A request for a design ends with the design. A request to build it goes on to the implementation once the open decisions are settled.
