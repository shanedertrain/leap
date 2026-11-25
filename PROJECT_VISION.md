# Project vision and product charter

## Audience and differentiation

Primary users: industrial R&D, manufacturing, quality, reliability and embedded/test engineers. Secondary users: researchers, students and data scientists. The application should be usable by a non-programmer while offering a headless API and reproducible workflows for advanced users.

The differentiator is the integration of editable datasets, linked exploratory plots, rigorous statistics, DOE, prediction profiling, quality and reliability in one offline application. Signal processing is a complementary engineering capability, not a prerequisite for the initial release. The long-term goal is broad functional parity with JMP/JMP Pro, not binary, UI or scripting-language compatibility.

## Non-negotiable principles

- Free official releases; no paywalls, accounts, required network calls, ads or paid features. Standard open-source licensing still permits third parties to charge for distribution/support.
- Rust-first, native cross-platform desktop app; shared headless engine. No webview as the default architecture unless an owner-approved ADR demonstrates compelling evidence and preserves offline operation.
- All published statistical features run locally on CPUs; GPU graphics are acceleration, not a dedicated-GPU prerequisite. Optional AI is never a calculation dependency.
- No reliance on our development servers, model endpoints, databases, fleet daemon, private code or credentials.
- Reuse before writing; prefer upstream improvements and composable dependencies; maintain provenance and license notices.
- Correctness before breadth. Expose assumptions, uncertainty, missing-data policy, convergence and limitations.
- Reproducibility, data ownership, accessibility, keyboard navigation and useful exports are first-class requirements.
- Public source and build instructions; community contributors need no access to internal infrastructure.

## Non-goals for initial releases

Exact JMP UI clone, JSL compatibility, proprietary project format fidelity, mandatory LLM, hosted collaboration, mobile client, universal plug-in ABI, implementing every advanced method natively, or supporting every file type. No unsupported claim of certification or regulated-industry suitability. No use of JMP branding or assets as our own; clear independent identity.

## Success criteria

A novice can import data, choose a statistically appropriate method, interpret warnings and export a report. An engineer can complete a DOE-to-optimization and SPC workflow offline. A developer can execute the same analysis via CLI with equivalent results. A contributor can add a validated analytical module without knowing the GUI framework. Users can recover projects, inspect data, and export results without vendor lock-in.
