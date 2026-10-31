/** Copy pools for the mock dataset. Real-looking, no lorem. */

export const people: readonly string[] = [
  "Priya", "Daniel", "Sam", "Alex", "Mei", "Jonas", "Fatima", "Tom", "Ingrid", "Rahul", "Chloe", "Marcus",
];

export interface MeetingTemplate {
  title: string;
  deck: string | null;
  topics: readonly string[];
  durationMin: [number, number];
}

export const meetingTemplates: readonly MeetingTemplate[] = [
  { title: "Weekly sync — Platform", deck: "Q3 roadmap.pptx", topics: ["migration date", "read path", "schema", "QA freeze", "infra capacity"], durationMin: [40, 55] },
  { title: "1:1 with Daniel", deck: null, topics: ["on-call rotation", "promotion packet", "the design review", "time off in December"], durationMin: [20, 30] },
  { title: "Vendor review", deck: "Vendor comparison.key", topics: ["contract terms", "SSO support", "pricing tiers", "data residency", "the pilot"], durationMin: [30, 45] },
  { title: "Design crit", deck: "Onboarding flows v4.pdf", topics: ["the empty state", "permission copy", "the second screen", "spacing", "the dark variant"], durationMin: [50, 65] },
  { title: "Planning", deck: "Sprint 42 plan.pptx", topics: ["sprint goals", "the search index", "carry-over", "the demo", "estimates"], durationMin: [45, 60] },
  { title: "Incident review — search outage", deck: "Postmortem 2026-10-14.pptx", topics: ["the timeline", "alerting gaps", "the rollback", "action items", "ownership"], durationMin: [40, 50] },
  { title: "Customer call — Northwind", deck: "Northwind QBR.pptx", topics: ["renewal", "the export feature", "their audit", "latency complaints", "training"], durationMin: [30, 45] },
  { title: "Hiring debrief", deck: null, topics: ["the system design round", "communication", "the take-home", "level", "references"], durationMin: [20, 30] },
  { title: "Architecture review — event bus", deck: "Event bus proposal.pptx", topics: ["ordering guarantees", "idempotency", "the outbox pattern", "backpressure", "schema registry"], durationMin: [55, 70] },
  { title: "Quarterly roadmap", deck: "Q4 roadmap.pptx", topics: ["headcount", "the mobile client", "search quality", "retention", "the platform migration"], durationMin: [55, 80] },
  { title: "Security sync", deck: null, topics: ["the pen test findings", "secrets rotation", "SOC 2 evidence", "the dependency scan"], durationMin: [25, 35] },
  { title: "Data model walkthrough", deck: "Meetings schema.pptx", topics: ["frame indexing", "FTS5", "the segment table", "retention", "backfill"], durationMin: [35, 50] },
  { title: "Launch readiness", deck: "Launch checklist.pptx", topics: ["the press date", "support runbook", "feature flags", "the rollback plan", "metrics"], durationMin: [40, 55] },
  { title: "Retro", deck: null, topics: ["what went well", "the deploy freeze", "review latency", "pairing", "meeting load"], durationMin: [40, 50] },
];

/** Sentence templates. `{topic}` is replaced; `{name}` by another participant. */
export const sentences: readonly string[] = [
  "So the thing I wanted to flag on {topic} is the timing. We said mid-November but infra needs two more weeks.",
  "That pushes QA into the holiday freeze.",
  "We could split it. Ship the read path first, then writes in January.",
  "Here's the dependency graph. The red boxes are the ones blocked on {topic}.",
  "I think {topic} is fine as is, but the write path needs the new schema first.",
  "Right, and that's what slide six is showing.",
  "Can we go back one? I missed the number on the left.",
  "{name}, you had a question about {topic} earlier.",
  "Yeah. My worry is that if {topic} slips we lose the window with the EU team.",
  "Let me take that offline and come back with a date by Thursday.",
  "Quick status from my side: the index rebuild finished last night and the numbers look right.",
  "The second week we lose the overlap with the Berlin office, so we need to decide before then.",
  "I'd rather we didn't add another flag for this. We already have three that nobody owns.",
  "Agreed. Let's put it in the plan as a stretch and revisit in the retro.",
  "Does anyone have context on why {topic} was deprioritised last quarter?",
  "It was mostly capacity. We had the outage and everything else moved right.",
  "Okay. I'll write it up and share it in the channel after this.",
  "One more thing on {topic}: the vendor said they can't do SSO until Q1.",
  "That's a blocker for the Northwind renewal, so we need an answer this week.",
  "Can we get a rough estimate? Even a range is fine.",
  "Three to five days if the schema is final. Double that if it isn't.",
  "Let's say five and see where we land.",
  "I'm sharing my screen now. Can everyone see the spreadsheet?",
  "Yes, we can see it.",
  "The column on the right is what we pay today. The middle one is their new tier.",
  "That's a bigger jump than I expected.",
  "It includes the audit logs, which we're paying for separately right now.",
  "Fair. So it's roughly flat if we consolidate.",
  "Let's move on to {topic}. {name}, this is yours.",
  "Thanks. Short version: it works, it's slow, and we know why.",
  "The scan takes about forty seconds on a ninety-minute meeting. We want that under two.",
  "Most of that is decoding thumbnails we never show. Lazy decoding should fix it.",
  "I can pair with you on that tomorrow morning if it helps.",
  "That would be great.",
  "On {topic}, the copy still says denied in two places. Apple's word is off.",
  "Good catch. I'll fix those before the review.",
  "Are we happy with the hairlines at half a pixel on the external display?",
  "They look right on the retina display. I haven't checked the external one.",
  "Let's check before we ship. It's the kind of thing people notice without knowing why.",
  "Anything else before we wrap up?",
  "No, I think we're good. Thanks everyone.",
  "I'll send the notes out this afternoon.",
  "Before we close, {topic} needs an owner. Any volunteers?",
  "I can take it. I'm already in that code.",
  "Perfect. Added you to the ticket.",
  "The last run was green, but it only covers the happy path.",
  "We should add the revoked-permission case. That's the one that bit us last time.",
  "How confident are we in the twenty-second estimate for diarization?",
  "On the long meetings it's closer to thirty. The copy says about twenty, which is honest enough.",
  "Let's keep the copy. The bar makes it obvious it's working.",
];

export const windowTitles: readonly { kind: "editor" | "browser" | "sheet"; title: string }[] = [
  { kind: "editor", title: "store.ts — meetings-tracker" },
  { kind: "editor", title: "transcript.rs — mt-core" },
  { kind: "browser", title: "Search quality dashboard" },
  { kind: "browser", title: "Vendor portal — pricing" },
  { kind: "sheet", title: "Capacity plan Q4.numbers" },
  { kind: "sheet", title: "Vendor comparison.xlsx" },
];

export const slideTitles: readonly string[] = [
  "Where we are", "Timeline", "Dependencies", "Risks", "Options", "Recommendation", "Capacity", "Open questions",
  "Decision needed", "Next steps", "What changed", "Metrics", "Scope", "Who owns what", "Rollout plan",
];

export const slideBullets: readonly string[] = [
  "Read path ships first; writes follow in January",
  "Two-week buffer before the holiday freeze",
  "Index rebuild: 40 s → under 2 s on long meetings",
  "SSO blocked on vendor until Q1",
  "Audit logs consolidated into the new tier",
  "Half-pixel hairlines verified on external displays",
  "Revoked-permission path needs coverage",
  "Diarization: 20–30 s on 90-minute meetings",
  "Owner needed for the search outage follow-ups",
  "Berlin overlap ends week two",
  "Three feature flags with no owner",
  "Pilot results due Thursday",
];
