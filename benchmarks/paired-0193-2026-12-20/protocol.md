# Paired repository investigations

Ye 0.19.3 on Windows, source revision 53ee9decf6f52d5c636c44ea573090cffa022d4a. Fourteen fresh GPT-6.3-astra sessions at default service tier. Each pair shares a read-only checkout and assignment. Native sessions must avoid Ye entirely. Ye sessions use it for every supported operation. No builds or prior benchmark data.

| Effort | Assignment |
| --- | --- |
| low | Compare CLI discovery, aliases, examples and dispatch |
| medium | Trace cross-platform include and exclude globs |
| high | Design compiler diagnostic and deduplication fixtures |
| xhigh | Check Git rename, mixed staging and unusual path reporting |
| max | Analyze noisy log compaction and failure retention |
| ultra | Check reference precision across imports, aliases and duplicate names |
| persistent | Model concurrent history writes, interrupted saves and cleanup |

Each agent targets 600 seconds of active work from its first timestamp. Preserve reported UTC times and command counts, flag timing deviations over 30 seconds and distinguish shell batches from individual commands. Assess whether reports provide traceable source evidence, a concrete failure scenario, a regression check and limitations. Record missing measurements as unknown.

Compare within pairs. Effort varies with task. Concurrent sessions share machine resources and caches. Single runs cannot establish general speedups. Command counts alone cannot establish token savings.
