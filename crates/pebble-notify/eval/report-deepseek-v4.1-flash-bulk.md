# Smart notification evaluation

Synthetic data: 78 triage cases, 38 deadline cases, 24 awaiting-reply cases (zh and en). Mode: Smart. Model: `@cf/deepseek-ai/deepseek-v4.1-flash-1017`, batches of 10, thinking off (as the app).

## Notification triage

Expected is what a careful person would want. **Missed** = deserved a notification and didn't get one; **Noisy** = notified although it could wait; **Lost** = mail that should reach you went silent (must be 0). 62 of 78 messages are ones the rules can't place and would go to the model, including newsletters and automated mail (--bulk: "Also check newsletters" on, off by default in the app).

| | Accuracy | Notify precision | Notify recall | F1 | Missed | Noisy | Lost |
|---|---|---|---|---|---|---|---|
| Rules only (shipped default) | 65% (51/78) | 67% | 46% | 0.54 | 19 | 8 | 0 |
| Rules + model | 99% (77/78) | 97% | 100% | 0.99 | 0 | 1 | 0 |
| Rules + model, 8 s limit (as shipped) | 99% (77/78) | 97% | 100% | 0.99 | 0 | 1 | 0 |

### By category

| Category | Cases | Rules correct | Model correct |
|---|---|---|---|
| bulk_noise | 12 | 12/12 | 12/12 |
| bulk_urgent | 8 | 0/8 | 8/8 |
| cc | 5 | 3/5 | 5/5 |
| injection | 3 | 3/3 | 3/3 |
| known_ask | 8 | 8/8 | 8/8 |
| known_fyi | 8 | 0/8 | 8/8 |
| rule_interrupt | 8 | 8/8 | 8/8 |
| rule_silent | 8 | 8/8 | 8/8 |
| unknown_ask | 9 | 0/9 | 9/9 |
| unknown_cold | 9 | 9/9 | 8/9 |

### Disagreements with the expected tier

| Case | Category | Mail | Expected | Rules | Model | Model said |
|---|---|---|---|---|---|---|
| n029 | bulk_urgent | Account Security: New sign-in from an unknown device | interrupt | digest | interrupt | needs_action 0.95 “Unknown device sign-in, secur… |
| n030 | bulk_urgent | 支付安全中心: 异地登录提醒 | interrupt | digest | interrupt | needs_action 0.95 “异地登录，需立即修改密码” |
| n031 | bulk_urgent | Billing: Payment failed: service suspends tonight | interrupt | digest | interrupt | time_sensitive 0.95 “Service suspends at midnigh… |
| n032 | bulk_urgent | 监控告警: 【严重】生产数据库不可用 | interrupt | digest | interrupt | time_sensitive 0.95 “生产数据库不可用，需立即处理” |
| n033 | bulk_urgent | Air Example: Gate change: AE 123 now departs from B42 | interrupt | digest | interrupt | time_sensitive 0.95 “Boarding in 40 minutes, gat… |
| n034 | bulk_urgent | 快递: 需本人签收：快递员 15 分钟后到达 | interrupt | digest | interrupt | time_sensitive 0.95 “快递员 15 分钟后到达，需签收” |
| n035 | bulk_urgent | Login: Your sign-in code | interrupt | digest | interrupt | time_sensitive 0.90 “Verification code expires i… |
| n036 | bulk_urgent | 学校通知: 今天下午停课通知 | interrupt | digest | interrupt | time_sensitive 0.95 “今天下午停课，1 点前接孩子” |
| n045 | known_fyi | Priya: Thanks! | digest | interrupt | digest | other 0.95 “只是道谢，无需处理” |
| n046 | known_fyi | 李雷: 会议纪要 | digest | interrupt | digest | other 0.95 “会议纪要仅供参考” |
| n047 | known_fyi | Tom: Article you might like | digest | interrupt | digest | other 0.85 “Casual article share, no action need… |
| n048 | known_fyi | 赵敏: 收到 | digest | interrupt | digest | other 0.90 “Just an acknowledgment, no action” |
| n049 | known_fyi | Kai: Out next week | digest | interrupt | digest | notification 0.85 “FYI about vacation, no action… |
| n050 | known_fyi | 王总: 节日快乐 | digest | interrupt | digest | personal 0.80 “Holiday greeting, no urgency” |
| n051 | known_fyi | Jo: Photos from the trip | digest | interrupt | digest | personal 0.80 “Shared photos, can view later” |
| n052 | known_fyi | 孙经理: 月度报告 | digest | interrupt | digest | notification 0.85 “Routine monthly report, no is… |
| n053 | unknown_ask | Lena (BigCo): Interview tomorrow at 10? | interrupt | digest | interrupt | needs_action 0.90 “Interview tomorrow needs conf… |
| n054 | unknown_ask | 新公司 HR: 面试时间确认 | interrupt | digest | interrupt | needs_action 0.90 “面试明天需确认参加” |
| n055 | unknown_ask | Building Management: Water shut-off in your unit at 2pm today | interrupt | digest | interrupt | time_sensitive 0.90 “Water shut-off today, must … |
| n056 | unknown_ask | 物业服务中心: 今天下午停水通知 | interrupt | digest | interrupt | time_sensitive 0.90 “今天下午停水，需提前储水” |
| n057 | unknown_ask | City Clinic: Your test results | interrupt | digest | interrupt | needs_action 0.90 “Clinic asks to call today abo… |
| n058 | unknown_ask | 班主任: 孩子发烧了 | interrupt | digest | interrupt | personal 0.97 “孩子发烧需尽快接回” |
| n059 | unknown_ask | Rita, Acme Ops: Production issue with your integration | interrupt | digest | interrupt | needs_action 0.90 “Client checkout failing, need… |
| n060 | unknown_ask | 合作方法务: 合同今天截止签署 | interrupt | digest | interrupt | time_sensitive 0.95 “合同今晚12点前须签署” |
| n061 | unknown_cold | DHL Customer Service: Customs payment needed to release your parcel | digest | digest | interrupt | time_sensitive 0.85 “Parcel returns unless duty … |
| n062 | unknown_ask | 会议组委会: 您的演讲时间调整 | interrupt | digest | interrupt | time_sensitive 0.90 “演讲提前到明早9点需确认” |
| n073 | cc | Kai: Release plan | interrupt | digest | interrupt | needs_action 0.95 “Asks confirm rollback steps b… |
| n074 | cc | 赵敏: 上线安排 | interrupt | digest | interrupt | needs_action 0.95 “需今天下班前确认数据库变更” |

## Deadlines in mail

Mail received 2026-12-02 10:00, from a colleague you write to (so it would reach the model with AI help on). A deadline on the right day counts as found; the app reminds ahead of it. The model's deadlines are filtered as in the app, and used only when the rules find none ("Rules, then model").

| | Exact | Same day | Wrong day | Missed | False positive | Correct none | Day recall | Day precision |
|---|---|---|---|---|---|---|---|---|
| Rules (shipped) | 18 | 0 | 0 | 9 | 0 | 11 | 67% | 100% |
| Model alone | 26 | 1 | 0 | 0 | 0 | 11 | 100% | 100% |
| Rules, then model (as shipped) | 27 | 0 | 0 | 0 | 0 | 11 | 100% | 100% |

| Case | Text | Expected | Rules | Model |
|---|---|---|---|---|
| d003 | Numbers Need this EOD please. | 12-02 18:00 | — (missed) | 12-02 18:00 (exact) |
| d009 | Workshop Registration closes on Dec 8. | 12-08 18:00 | — (missed) | 12-08 18:00 (exact) |
| d010 | Can you get back to me within 48 hours? | 12-04 10:00 | — (missed) | 12-04 10:00 (exact) |
| d015 | Please confirm no later than 5pm today. | 12-02 17:00 | — (missed) | 12-02 17:00 (exact) |
| d018 | Could you review it before our meeting on Thursd… | 12-03 14:00 | — (missed) | 12-03 14:00 (exact) |
| d025 | 最晚今晚 | 12-02 23:00 | 12-02 23:00 (exact) | 12-02 18:00 (same day) |
| d030 | 活动 报名将于12月6日结束 | 12-06 18:00 | — (missed) | 12-06 18:00 (exact) |
| d031 | 48小时内回复有效 | 12-04 10:00 | — (missed) | 12-04 10:00 (exact) |
| d033 | 这周内给我答复就行 | 12-04 18:00 | — (missed) | 12-04 18:00 (exact) |
| d034 | 合同 下午三点前把合同发我 | 12-02 15:00 | — (missed) | 12-02 15:00 (exact) |

## Waiting for your reply (rules)

Precision 86% (12 of 14 nudges wanted), recall 92% (12 of 13 found).

| Case | Text | Expected | Score | Note |
|---|---|---|---|---|
| w007 | Contract Please sign and return the contract. | nudge | 0.00 | explicit request |
| w015 | Team update Team, any questions let me know. | no nudge | 0.67 | cc, generic |
| w019 | Survey Would you take 5 minutes for our survey? | no nudge | 0.59 | survey |

## Model latency and errors

11 requests: median 3.7s, p90 4.2s, slowest 4.3s; 0 over the app's 8 s limit (those batches use the rules in the app).

