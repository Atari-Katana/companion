| Stage | Count | Mean (ms) | Median (ms) | p95 (ms) | p99 (ms) | Excl Mean (ms) |
|---|---:|---:|---:|---:|---:|---:|
| Message ingestion | 30 | 0.007 | 0.006 | 0.008 | 0.008 | 0.007 |
| Session lookup | 30 | 0.607 | 0.624 | 0.711 | 0.758 | 0.607 |
| Persona loading | 30 | 0.000 | 0.001 | 0.001 | 0.001 | 0.000 |
| Memory retrieval | 30 | 42.212 | 62.837 | 88.469 | 90.616 | 42.212 |
| Emotional appraisal | 30 | 0.007 | 0.007 | 0.008 | 0.009 | 0.007 |
| Context assembly | 30 | 0.017 | 0.019 | 0.031 | 0.034 | 0.015 |
| Token counting | 30 | 0.002 | 0.002 | 0.003 | 0.004 | 0.002 |
| Prompt construction | 30 | 0.001 | 0.001 | 0.001 | 0.001 | 0.001 |
| Prompt serialization | 30 | 0.014 | 0.011 | 0.037 | 0.039 | 0.014 |
| Inference dispatch | 30 | 1.959 | 2.040 | 3.127 | 3.265 | 1.959 |
| Connection reuse | 30 | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 |
| First-token receipt | 30 | 1608.378 | 1631.879 | 2946.457 | 2967.915 | 1608.378 |
| First-token delivery | 30 | 0.019 | 0.018 | 0.022 | 0.027 | 0.019 |
| Subsequent token delivery | 30 | 1336.540 | 1435.429 | 1670.070 | 2136.540 | 1336.540 |
| Response completion | 30 | 1336.559 | 1435.447 | 1670.088 | 2136.558 | 0.003 |
| Turn finalization | 30 | 0.226 | 0.223 | 0.270 | 0.313 | 0.226 |
| Memory persistence | 30 | 2965.326 | 2489.462 | 7439.698 | 12067.236 | 2965.326 |
