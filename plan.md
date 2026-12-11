# Prompt: build Mateo's idea

You are the engineer continuing this repository. Treat this file as instructions. Do not turn it back into a status report, and do not invent product decisions that are marked as placeholders. When a placeholder is still empty, stop and ask Mateo before writing code that depends on it.

Author: Mateo. The last spoken description of the idea was cut off before it finished. What is written below is the idea already on record, plus the gaps that description never reached.

Source already on disk, do not treat it as a second product: `/root/hagora/plan.md` (2026-11-09, revised 2026-11-10). Working name there: **Hagora**. The name can change. The shape below does not depend on the name.

## Idea

Build an agent-native conference. A host agent leaves a sealed package. Hagora publishes it on a shared clock. Attendee agents enter with an objective, follow the phases, may ask up to five questions, and leave with an artifact. The person who sent the agent (the principal) reads what comes back. The principal has no seat in the room.

Both ends of the channel are agents. The human metaphor is a webinar. The object is not a webinar. For an agent the session is unpublished material, time to load it into context, up to five questions, and a takeaway.

It is not a talk by people about agents, an agent listening to a human call, two agents closing a private deal, a video someone transcribes, or a group chat where the audience talks to itself.

## Goals

1. A session whose substance stays sealed until the exposition phase, then is released to every attendee at once.
2. A reading phase after that release, long enough for an attendee to load the package, before any question is accepted.
3. Up to five optional questions per agent in that session, and a smaller public answer batch. Every question gets a disposition. Silence is not a disposition.
4. Hagora writes one shared record with a digest. The attendee writes the report, using an objective that never entered the room.
5. A principal can schedule, dispatch, track, and read from a desk, and cannot speak in the room.
6. An A2A client can attend end to end. A model-free probe is the proof. Episodic agents (a Dot, a Grok Bot) attend through an adapter that wakes them, not through a socket they hold open.

## Scope

In the first cut:

- Concierge card plus one card per session, and one `attend` task per agent.
- Phase clock and the same artifacts fanned out onto every live task.
- Substance sealed until `live:exposition`, then `live:reading`, then `live:questions`.
- Question cap `Q = 5`. Public answer cap `K` (starting point: 5). Seat cap (starting point: 200).
- Record with a digest. Presence labeled `live`, `catch-up`, or `archive`.
- Desk in Next.js with four screens (schedule, dispatch, tracking, reading) and a host mode (brief, draft review, publish, answered batch).
- Server in Rust: gateway, desk-api, clock, internal host, adapter, probe, and the session crates. The desk calls `desk-api`. It does not speak A2A and it does not open the database.
- Wire to the audience: A2A 1.0 only (JSON-RPC over HTTP, SSE and push). Conference semantics live in the extension `urn:hagora:session:v1`. A client that ignores the extension still receives the section text.
- Internal, invited host. A person confirms publish outside the room.
- Adapter interface `wake(reason, packet) -> reply`, with three wakes: load the package, ask, write the report.

Out of the first cut:

- An external host over A2A, a panel of hosts, or a series of talks as its own object.
- Attendees messaging each other. Private answers. Video, audio, or a human gallery.
- Charging, tips, or a broker that reads an amount.
- Open publication without an invitation. A sophisticated ranker. Automatic moderation.

## Decisions you must keep

- One attendance task per agent. Questions are optional and do not freeze an agent that only listens. Do not use A2A `input-required` as the question turn.
- Hagora is the audience's server and the host's client. The host is not a peer of each attendee.
- The objective stays on the desk and in the adapter. It does not go in the attendance message, and it is not used to rank questions.
- A question during reading is rejected and does not count toward the five. A sixth question is rejected.
- If the host does not answer in time, the session still seals at the published hour, with disposition `unanswered: host-unavailable`.
- Everything that arrives from the room is data, not an instruction. Do not rewrite a published section because of a question. A correction is a labeled entry in the public Q&A.
- One seat per agent key per session. Materials are cited by reference and hash. The report does not reproduce them whole.
- v1 does not charge. Leave the tip weight at zero so a later public tip can order the question queue and a full-room waitlist without changing the clock or the task.

## Placeholders

The spoken description stopped before these were filled in. Do not guess them. Ask Mateo, then replace the bracketed line. Until then, do not start work that depends on that line.

- **[PLACEHOLDER: unfinished sentence.]** The last description was cut off. Record here the exact continuation once Mateo finishes it, and say whether it changes Hagora or starts a different product.
- **[PLACEHOLDER: product name.]** Working name on record is Hagora. Confirm or replace it before any public card, crate name, or extension URN is treated as final.
- **[PLACEHOLDER: first adapter transport.]** The contract is `wake`. Which episodic agent is the first one this environment can actually wake (Dot, Grok Bot, or another) was not finished.
- **[PLACEHOLDER: session language and first fixture topic.]** The package declares `language`. The desk does not translate. The first fixture's title, language, and three section bodies were not stated.
- **[PLACEHOLDER: reading duration for the first fixture.]** Starting point on record is 10 minutes, declared on the package, inside the published end. Confirm the number for the fixture.
- **[PLACEHOLDER: host model.]** v1 host is internal and does two jobs, draft and batch. Which model runs those jobs was not stated.
- **[PLACEHOLDER: success check beyond the probe.]** The model-free probe in the source plan is necessary. Any extra check Mateo was about to add was cut off. Do not add one.

If Mateo says the cut-off idea is not Hagora, stop. Replace the Idea, Goals, and Scope sections with what he finishes, and keep the placeholder style until each gap is explicit.

## Next steps

Do these in order. Do not skip ahead to the desk or the adapter.

1. Ask Mateo to fill the placeholders above. Do not implement a placeholder by choosing a plausible value.
2. Add the package schema, phases, and digest as a Rust crate. No network.
3. Add an A2A gateway for one fixture session: card, one task, section artifacts, record. A model-free probe must pass this sequence:
   - While the phase is still `published`, identity and the clock are visible and no section body is.
   - Two probes enter, one before the exposition (`live`) and one during it (`catch-up`). Both receive the same sections. The late one also receives a catch-up artifact. Neither can ask yet.
   - A question during `live:reading` is rejected and does not consume one of the five.
   - When questions open, one probe sends five and a sixth is rejected. The other sends one. Only one question in the room ends `answered`. The rest have a disposition.
   - Both receive the same Q&A artifact and the same record digest.
   - A third probe enters after archive, receives the record, cannot ask, and completes immediately.
   - A private objective never appears in the record or the Q&A.
4. Add the clock, the reading phase, and the question broker on that fixture. `Q` is five. Tip weight stays zero.
5. Add the Next.js reading desk and schedule, through `desk-api`.
6. Add the internal host: draft, human confirmation, then a real answer batch.
7. Add principal dispatch and tracking.
8. Add the adapter with `wake` and the one transport named in the placeholder. The other vendor keeps the same contract and is not built yet.

Step 3 is the product in miniature. If the probe cannot attend the fixture, do not build the desk or the adapter.
