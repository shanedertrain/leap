# Performance and hardware requirements

Targets are hypotheses until measured. Optimize for ordinary user workstations, not inference servers. Minimum test profile: 4 cores, 8 GiB RAM, integrated graphics, SSD; reference: 8 cores, 16 GiB, integrated graphics, SSD; engineering: 12+ cores, 32 GiB; Apple Silicon and representative Windows/Linux systems. Record exact hardware, OS, drivers, display resolution, power mode, free RAM and storage. CPU statistical path mandatory, no dedicated GPU/CUDA requirement; supported graphics fallback tested and documented. Avoid overpromising identical performance on every profile.

| Metric | Reference target |
|---|---|
| Cold startup to useful UI | <=3 s, measure separately from project opening |
| Pan/zoom and grid scrolling | Aim 60 FPS; p95 frame <=16.7 ms on defined viewport/workload |
| Cached linked selection | p95 <=50 ms, distinguish exact uncached query |
| Interaction during analysis | No prolonged UI stalls; p95 input-to-visible-response <=100 ms |
| Idle | Near-zero sustained CPU, no unnecessary polling |
| Cancellation | UI acknowledgement <=100 ms; cooperative job stops within measured method-specific bound |
| Data larger than RAM | Bounded paging/queries for supported operations; clear unsupported-method error |
| Recovery | No committed data corruption on resource failure or cancellation |

Resource manager: reserve OS headroom dynamically; cap CPU workers across Rayon, query engine, BLAS and subprocesses; memory budget for caches, query intermediates, numerical workspaces and staging; backpressure and spill to controlled per-project temp location with disk budget; GPU buffer caps and device-loss recovery. A query engine memory pool alone is not a process-wide hard cap. Instrument RSS, allocator peaks, VRAM estimates, IO, temporary files and allocation/copy paths; resource errors surface as actionable messages. Algorithms needing dense matrices estimate workspace first, reject or offer explicit approximation if insufficient. Never silently subsample statistical inputs. Benchmark cold/warm, single/concurrent jobs, cancellation and constrained memory. See benchmarks/BENCHMARK_PROTOCOL.md for exact datasets and reporting.
