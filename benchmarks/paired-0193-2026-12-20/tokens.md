# Actual token usage

T3 recorded complete main-agent turnTokenUsage for all 14 GPT-6.3-astra turns. Matched each by delegated task ID. Excludes parent work. Total includes cached input. Reasoning is included in output. Changes are relative to native. These counts do not measure cost or answer quality.

| Tokens | Native | Ye | Change |
|---|---:|---:|---:|
| Input | 19,693,082 | 18,752,961 | -4.8% |
| Cached input | 19,235,717 | 18,364,841 | -4.5% |
| Uncached input | 457,365 | 388,120 | -15.1% |
| Output | 92,924 | 74,114 | -20.2% |
| Reasoning within output | 25,359 | 21,298 | -16.0% |
| Total | 19,786,006 | 18,827,075 | -4.8% |
| Uncached input + output | 550,289 | 462,234 | -16.0% |

| Effort | Native total | Ye total | Change | Native uncached + output | Ye uncached + output | Change |
|---|---:|---:|---:|---:|---:|---:|
| low | 3,215,266 | 1,284,811 | -60.0% | 62,694 | 41,314 | -34.1% |
| medium | 3,056,466 | 2,726,412 | -10.8% | 73,735 | 54,161 | -26.5% |
| high | 3,189,726 | 2,726,831 | -14.5% | 79,305 | 61,672 | -22.2% |
| xhigh | 2,119,725 | 3,518,064 | 66.0% | 79,308 | 73,611 | -7.2% |
| max | 2,699,897 | 2,353,930 | -12.8% | 93,433 | 71,459 | -23.5% |
| ultra | 2,722,059 | 3,731,132 | 37.1% | 80,069 | 74,649 | -6.8% |
| persistent | 2,782,867 | 2,485,895 | -10.7% | 81,745 | 85,368 | 4.4% |

Excluding persistent due to possible automatic routing in the baseline, total change was -3.9% and uncached input plus output changed by -19.6%. Each effort used a different task. One run per condition cannot establish a general saving.

[Per-agent counts](tokens.csv) · [Investigation results](results.md)
