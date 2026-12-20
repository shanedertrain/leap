> **Updated 2026-12-19:** Repository relicensed to **MIT + NO CLAUDE License (`MITNC-1.0`)**
> (`Copyright (c) 2026 Albatross Automata`; see [`LICENSE`](LICENSE)).
> Previous GPL-3.0-or-later planning notes below are retained for historical reference.

# Licensing and attribution policy

**Proposed application license: GPL-3.0-or-later**, pending exact compatibility audit and owner approval. Free official releases; open-source licenses permit commercial use and redistribution, so this is not a noncommercial restriction. GPL obligations generally concern distribution/conveyance, not mere private use. AGPL adds obligations for applicable modified network-interactive versions. This planning document is not a legal determination; obtain qualified review for ambiguous combinations or release obligations.

Independent reusable first-party numerical/plot libraries and SDK may be MIT OR Apache-2.0 if genuinely separable and no incompatible borrowed code; documentation CC BY 4.0 for original content if approved. Do not relicense upstream material just because repository root chooses GPL. Preserve original copyright notices, LICENSE/NOTICE files, source offers where required and modified-file notices; document exceptions at file/component level using SPDX identifiers. Track data, fonts, icons, fixtures, images, models and bundled binaries as well as source and Rust crates.

## Compatibility policy

MIT/BSD and Apache-2.0 commonly compatible with GPLv3 combined works subject to their obligations. Apache-2.0 is not compatible with GPL-2.0-only combinations. GPL-2.0-or-later may permit GPLv3 election; GPL-2.0-only cannot be assumed compatible with GPLv3. MPL/LGPL have conditions; inspect exact file licenses and linking/distribution. GPLv3/AGPLv3 have special compatibility provisions; AGPL network requirements can apply to combined work. If meaningful AGPL code is necessary, evaluate AGPL-3.0-or-later for app and seek approval; don't assume a subprocess automatically removes copyleft obligations. Separate mere aggregation from combined derivative work via actual integration and legal review. No copying GPL-incompatible or unlicensed code. Attribution alone is insufficient. Do not reuse proprietary source, reverse-engineered protected implementation, trademarks, docs/assets beyond permitted rights; independent implementation of public algorithms with citations is fine subject to relevant rights.

## Process

1. Before copying or adding dependency, pin upstream revision and inspect license texts, notices, file exceptions, dependency tree and asset terms.
2. Document reuse mechanism (dependency/adapt/fork/reference/independent), files and changes, license compatibility and distribution plan via provenance template.
3. Use `cargo-deny` and `cargo-about` or equivalent with reviewed policy; include Python/R/native and asset inventory not covered by Cargo. Unknown/ambiguous licenses block integration until resolved. Record approved exceptions narrowly.
4. Maintain LICENSE, NOTICE, ACKNOWLEDGMENTS.md, THIRD_PARTY_LICENSES.md, SPDX per-file info and provenance records. Include required texts in installers and source distribution, supply corresponding source and build scripts under applicable terms.
5. Final gate: review actual shipped artifact and SBOM, not just source manifest; verify notices, source availability and platform runtime redistributability. Legal decision recorded in ADR.

Primary guidance: https://www.gnu.org/licenses/gpl-3.0.html ; https://www.gnu.org/licenses/agpl-3.0.html ; https://www.gnu.org/licenses/license-list.html ; https://www.apache.org/licenses/LICENSE-2.0 ; https://spdx.org/licenses/ . Consult actual upstream licenses at pinned revisions.
