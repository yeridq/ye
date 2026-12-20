# Ye 0.19.3 paired benchmark

All 14 agents reported 598 to 603 seconds of work. Both groups had a median of 600 seconds. Each report supplied source locations, concrete cases, regression suggestions and limitations. These are completeness checks only. Findings were not independently scored for accuracy.

| Effort | Task | Native seconds | Ye seconds | Evidence |
| --- | --- | ---: | ---: | --- |
| low | CLI discovery | [598](low-native.md) | [601](low-ye.md) | Both flagged ffprobe discovery and rg help. Native also found menu omissions. Ye reproduced timed dispatch failures. |
| medium | Path handling | [602](medium-native.md) | [600](medium-ye.md) | Both found glob ordering, directory exclusions and empty-result differences. Ye ran 54 valid targeted comparisons. Native also examined PowerShell filters. |
| high | Diagnostics | [603](high-native.md) | [600](high-ye.md) | Ye reproduced four native predictions including TypeScript omission and clipped message collisions. Native modeled context eviction. |
| xhigh | Git review | [600](xhigh-native.md) | [600](xhigh-ye.md) | Both flagged rename inflation, status and filename handling. Native tested relative diffs. Ye reproduced path filter omissions. |
| max | Log compaction | [600](max-native.md) | [601](max-ye.md) | Both found passing tests and clean counters hiding errors. Ye reproduced quota boundaries. Native modeled replay clipping. |
| ultra | Reference navigation | [601](ultra-native.md) | [600](ultra-ye.md) | Both found import selection gaps. Native isolated analyzer alias behavior. Ye found false zero results with reload disabled. Fixtures differed. |
| persistent | Run history | [600](persistent-native.md) | [600](persistent-ye.md) | Both modeled the same six risks including purge reversal and self-eviction. No live confirmation. Possible baseline contamination. |

## Interpretation

Every pair identified at least one common issue. Six Ye agents exercised the installed product directly. Their native counterparts were forbidden to run the product under review. This gives the Ye group a verification advantage. The [protocol](protocol.md) measures investigation under those constraints. It cannot isolate the effect of Ye on general coding productivity.

The persistent native agent saw a possible Ye truncation marker during one early search. Exclude this pair from strict tool comparisons. The persistent Ye agent omitted --no-store on its first tools call, so automatic maintenance may have run. Neither agent reported querying live history.

The [actual token comparison](tokens.md) shows 4.8% lower total usage and 16.0% lower uncached input plus output with Ye. Command counts mix shell batches, individual invocations and fixture calls. Fixed time budgets, one pair per task and shared resources limit generalization. Costs were not measured.
