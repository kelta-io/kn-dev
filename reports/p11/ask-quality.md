# How well Ask answers

Written by `scripts/report-questions.sh` from the recorded answers (kn-dev spec p11/03 R44, R45). Do not edit it.

- Model: `claude-sonnet-5-6`
- Prompts: `core-report-pick` 1, `core-report-draft` 1
- Ordinary questions: **53 of 55** (96%, at least 85% are needed)
- Traps: **5 of 5** (all are needed)
- Model calls: 63, with 615626 tokens in and 29519 out

A draft passes when every expected figure is in its result, for the same groups and no others. More figures beside them, words, order and layout do not count.

| Questions | Passed |
|---|---|
| Plain | 38 of 40 |
| Change a report | 10 of 10 |
| Asked back | 5 of 5 |
| Traps | 5 of 5 |

## Questions that do not pass

- `euro-category` "Value of our orders in euros by product category this year": it asks back beside the report
- `most-tickets` "Which account opened the most tickets?": other figures
