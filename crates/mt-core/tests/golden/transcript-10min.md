# Q4 planning sync

- **When:** 2026-10-31 14:02 – 14:12 UTC (10 min 1 s)
- **App:** Microsoft Teams
- **Participants:** Priya Natarajan, Tom Reilly, Speaker 1, Mihir Shilpi, Me
- **Snapshots:** 5 · **Transcript:** 41 segments · **Speaker names:** Teams roster + voice clustering
- **Truncated:** transcription was cut off before the end

## Transcript

![00:00](frames/frame-000000000.jpg)

**[00:00] Me** — Morning everyone, let's get started.

**[00:04] Priya Natarajan** — Thanks. First item is the launch date. We're tracking three blockers for the November launch. Legal, the vendor contract, and the load test.

**[00:19] Me** — Can we take them one at a time?

**[00:22] Priya Natarajan** — Sure. The load test is scheduled for Thursday.

**[00:29] Speaker 1** — Infra has the cluster ready, we just need the final build. I'll ping release engineering after this call.

**[00:41] Me** — Great, thanks.

![01:01](frames/frame-000061230.jpg)

**[01:02] Priya Natarajan** — This slide has the dependency chart. The red boxes are the items that block the launch.

**[01:15] Tom Reilly** — The vendor contract is still with legal. They promised comments by Friday.

**[01:30] Me** — What happens if Friday slips?

**[01:34] Tom Reilly** — Then the launch moves to the second week of November.

**[01:41] Priya Natarajan** — Let's not plan for that yet.

**[02:10] Speaker 1** — On the load test: we saw p99 latency <300 ms & no errors. That was with half the traffic.

**[02:40] Me** — \*Full* traffic is the real question.

**[02:44] Speaker 1** — Agreed, the full run is Thursday night.

![03:02](frames/frame-000182000.jpg)

**[03:05] Priya Natarajan** — Moving on. Marketing wants a launch blog post. Draft is due next Wednesday.

**[03:20] Me** — I can review it Wednesday afternoon.

**[04:00] Priya Natarajan** — Next, pricing. Finance approved the new tiers.

**[04:07] Tom Reilly** — Do the tiers need legal review as well?

**[04:12] Priya Natarajan** — Only the enterprise terms.

**[04:16] Tom Reilly** — Okay, I'll fold that into the contract thread.

**[05:00] Speaker 1** — Support asked for a runbook before the launch. I'll write it with the on-call team.

**[05:20] Me** — Let's make that a launch blocker too.

**[05:30] Priya Natarajan** — Fine, that makes four blockers.

![07:00](frames/frame-000420500.jpg)

**[07:01] Priya Natarajan** — I'm sharing the rollout plan from my desktop now. Phase one is ten percent of accounts on the Monday.

**[07:14] Speaker 1** — And we keep the old path warm for a week.

**[07:25] Me** — What's the rollback trigger?

**[07:28] Speaker 1** — Error rate above two percent for ten minutes.

**[08:00] Tom Reilly** — I'll send the legal follow-up today.

**[08:20] Me** — Perfect. Anything else?

**[09:00] Priya Natarajan** — Just a reminder about the retro next Friday.

**[09:20] Me** — Thanks all, talk soon.

**[09:35] Tom Reilly** — Bye everyone, I'll take the legal follow-up and _(partial — transcription cut off)_

## Later snapshots

![09:58](frames/frame-000598000.jpg)
