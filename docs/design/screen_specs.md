# Screen specifications and state contract

Design reference for the Pustman workbench.

This specification covers **20 screen families and 61 concrete state rows** in [screen_state_matrix.csv](screen_state_matrix.csv). S27 and S28 are later coverage maps; they do not imply detailed parity. Team collaboration screens (members, invitations, sharing, comments, cloud review, notifications) are out of scope.

Read with [design_system.md](design_system.md). Use the fixtures in [fixtures/](fixtures/) as the data source; the scenario is the Commerce API collection with a Development environment.

## Stages and priority

| Code | Meaning |
| --- | --- |
| M1-P0 | Required for the first-useful-request path. |
| M1-P1 | Complete in the next pass of the same milestone before calling milestone 1 finished. |
| M2-map | Inventory and further specification for protocol-specific workflows and automation; not detailed parity yet. |
| M3-map | Inventory and further specification for organization and ecosystem surfaces; not detailed parity yet. |

Requirement IDs R01–R28 are stable traceability IDs; the CSV repeats the matching ID on every state row. Gaps (R16–R23) are retired collaboration requirements.

## Shared layout and interaction contract

Use the shared components and the token system. Design at 1440×900, verify 1280×800, and cover light and dark themes. Most states are variants or panels, not new top-level destinations.

The URL, method, environment, request identity and Send action stay discoverable. Collapse secondary regions before narrowing code below useful readability. Keep navigation state and pane sizes personal.

Every reusable control also needs applicable default, hover, focus, selected, disabled-with-reason, and loading behavior. These mechanical component states are not duplicated as full-screen CSV rows. Annotate focus order, dialog focus return, keyboard behavior, asynchronous announcements and error associations. Verify them in GPUI tests; a static mock does not prove accessibility.

## Response snapshot versus current editor: required behavior

Maintain three separate concepts in the proposed model:

1. **Current editor draft:** the request configuration being edited now, with an unsaved/saved status.
2. **Execution context:** a captured representation of the method, URL/parameters, environment identity, relevant configuration and revision at the moment Send was invoked, plus an execution ID and timestamp.
3. **Execution result:** response data, transport outcome and assertion results attached to that execution.

An environment change, variable edit, auth change or body edit must never rewrite an already displayed response or test result. Show **Response from previous request settings** when the current draft differs from the captured context; expose the previous environment and timestamp. A fresh Send creates a new result, while the preceding result remains visibly historical if retained.

The execution capture must not persist secret values merely to support a visual comparison. Keep safe references or redacted diagnostic fields and label omissions. If the backend cannot establish a revision relationship, show **Revision not recorded** instead of claiming the result tested the current draft.

History opens a read-only historical view or a separate tab. **Open request settings as new draft** is an explicit action. A dirty current draft is retained unless the user explicitly chooses replacement. Define snapshot retention and access before implementation.

## Execution invariants

- Transport completion, HTTP response status and assertions are independent. Keep 200 with a failed assertion, expected 401 with a passed negative check, no-response transport failure, 204 with no body, and canceled-wait states distinct.
- Canceling a client wait does not guarantee that a server-side mutation stopped or rolled back.
- Switching an environment never sends a request automatically.
- Preserve a permitted local draft after failures. Do not offer export/copy as a bypass when current policy forbids it.

## Screen index

| Screen | Family | Stage | Requirement |
| --- | --- | --- | --- |
| S01 | Workspace overview and switcher | M1-P0 | R01 |
| S02 | Workbench, collection tree and tabs | M1-P0 | R02 |
| S03 | HTTP composer and data editors | M1-P0 | R03 |
| S04 | Send and execution outcome | M1-P0 | R04 |
| S05 | Response inspection and freshness | M1-P0 | R05 |
| S06 | Authorization and inheritance | M1-P0 | R06 |
| S07 | Environment selection and variable resolution | M1-P0 | R07 |
| S08 | Environment editor and secret references | M1-P0 | R08 |
| S09 | Scripts and individual test results | M1-P0 | R09 |
| S10 | Collection overview and organization | M1-P1 | R10 |
| S11 | Collection Runner setup | M1-P1 | R11 |
| S12 | Collection run progress and results | M1-P1 | R12 |
| S13 | History and response snapshots | M1-P1 | R13 |
| S14 | Import and duplicate handling | M1-P0 | R14 |
| S15 | Search and command overlay | M1-P1 | R15 |
| S24 | Local and Git state | M1-P0 | R24 |
| S25 | Draft recovery | M1-P0 | R25 |
| S26 | Preferences, density and accessibility | M1-P1 | R26 |
| S27 | Protocol and automation extension map | M2-map | R27 |
| S28 | Organization and ecosystem extension map | M3-map | R28 |

## S01 · Workspace overview and switcher

**Stage:** M1-P0 · **Requirement:** R01

**Purpose:** Orient a returning developer or a newly joined teammate in Orbit Labs / Commerce API.

**Data and content:** Workspace purpose, visibility, effective access, shared collections/environments, first useful request, current location, recent changes.

**Required states:** Workspace ready; Empty workspace; Restricted workspace.

**Acceptance:** A returning user can resume work and find List orders and credential setup. No-access results reveal only permitted metadata.

## S02 · Workbench, collection tree and tabs

**Stage:** M1-P0 · **Requirement:** R02

**Purpose:** Move between requests while preserving editing context.

**Data and content:** Collection/folder/request hierarchy; request tabs; active selection; dirty/save state; environment; resizable request/response split.

**Required states:** Clean saved tab; Dirty request tab; Close dirty tab; Save failed.

**Acceptance:** Closing a dirty tab offers a clear keep/save/discard route. A failed save retains the draft and never changes its badge to Saved. Personal panel positions are not shared with teammates.

## S03 · HTTP composer and data editors

**Stage:** M1-P0 · **Requirement:** R03

**Purpose:** Specify the exact HTTP request before sending.

**Data and content:** Method, URL, query rows, headers, body mode and body, enabled rows, generated auth headers and edit source.

**Required states:** Repeated query keys; Invalid JSON body; Disabled parameter/header; Generated authorization header.

**Acceptance:** Repeated query keys survive round trips between URL and table. Generated auth headers lead to the auth source. Validation never silently rewrites the intended payload.

## S04 · Send and execution outcome

**Stage:** M1-P0 · **Requirement:** R04

**Purpose:** Run a request and show what happened without conflating transport, HTTP status and assertions.

**Data and content:** Execution ID; method/endpoint snapshot; environment identity; start/end time; HTTP status when present; transport error; cancellation state.

**Required states:** No execution yet; Sending; HTTP 200 received; HTTP 401 received; Transport failure; Client canceled.

**Acceptance:** A DNS failure has no invented HTTP status. A 401 retains its server body. Cancellation says the client stopped waiting and does not claim the server rolled back a mutation.

## S05 · Response inspection and freshness

**Stage:** M1-P0 · **Requirement:** R05

**Purpose:** Inspect body, headers, cookies, timing and size from one concrete execution.

**Data and content:** Execution snapshot, formatted/raw content, body type, search/filter, response metadata, test link and current-editor mismatch.

**Required states:** 204 No Content; Large response; Binary response; Filter has no matches; Editor differs from response.

**Acceptance:** Editing the URL, environment or auth after a send does not rewrite the old response. The viewer identifies the earlier execution and offers an explicit rerun; 204 displays No content.

## S06 · Authorization and inheritance

**Stage:** M1-P0 · **Requirement:** R06

**Purpose:** Identify and change the effective auth source without exposing credentials.

**Data and content:** Inherited parent and auth type; request override; no-auth state; secure variable/vault reference; generated fields; availability.

**Required states:** Inherited authorization; Request override; Missing credential reference.

**Acceptance:** Users can navigate to parent auth or choose a request override. Workspace membership is never presented as API authorization. Fake fixture credentials remain masked by default.

## S07 · Environment selection and variable resolution

**Stage:** M1-P0 · **Requirement:** R07

**Purpose:** Explain where the next request will go and which value wins.

**Data and content:** Active environment; resolution source; unresolved token; shadowed alternatives; effective endpoint; local/shared value context.

**Required states:** Environment changed after send; Unresolved variable; Shadowed variable; No active environment.

**Acceptance:** Changing environment never sends a request automatically. Scope precedence is preserved. The previous response retains its old environment identity and is marked as earlier context.

## S08 · Environment editor and secret references

**Stage:** M1-P0 · **Requirement:** R08

**Purpose:** Manage shared configuration and each user's personal credential separately.

**Data and content:** Variable definitions; local/shared values; scope; secure reference; secret access; masked value; source and role.

**Required states:** Viewer edits local value; Editor changes shared value; Shared secret inaccessible; Vault locked/unavailable.

**Acceptance:** A local value overrides the shared definition without changing it. Secret values resolve from the OS keychain and are never shown in plain text.

## S09 · Scripts and individual test results

**Stage:** M1-P0 · **Requirement:** R09

**Purpose:** Write pre-request/post-response logic and inspect assertions.

**Data and content:** Script phase; collection/folder/request origin; editor; runtime exception; pass/fail/skip rows; associated execution.

**Required states:** Assertions passed; 200 with failed assertion; Expected 401 test passed; Script exception.

**Acceptance:** Show 200 plus failed tests and expected 401 plus passed negative checks. A pre-request failure is distinct from an HTTP error. Script hierarchy is collection → folder → request for both phases.

## S10 · Collection overview and organization

**Stage:** M1-P1 · **Requirement:** R10

**Purpose:** Understand and organize reusable API work.

**Data and content:** Commerce API description; requests/folders; inherited settings; examples; resource access; save and revision context.

**Required states:** Collection ready; Collection read only.

**Acceptance:** Read-only users can discover/run accessible requests and use permitted copy/fork paths. A duplicate is identified as a new artifact; a duplicate tab does not imply a new saved request.

## S11 · Collection Runner setup

**Stage:** M1-P1 · **Requirement:** R11

**Purpose:** Prepare a bounded functional HTTP run.

**Data and content:** Selected requests/order; environment; iterations; data preview; delay; persistence options; execution target.

**Required states:** Run configured; Invalid iteration data; No requests selected.

**Acceptance:** The start action identifies the chosen environment, count and dataset. Invalid data blocks a misleading run start and preserves the selection for correction.

## S12 · Collection run progress and results

**Stage:** M1-P1 · **Requirement:** R12

**Purpose:** Find the failed request/iteration and understand the evidence.

**Data and content:** Run ID; request revision if recorded; environment; iteration; execution and assertion outcomes; skipped/canceled counts; payload retention.

**Required states:** Run in progress; Assertion failure drilldown; Canceled and skipped; Payload not retained.

**Acceptance:** A canceled run is not marked passed. Missing request/response payloads do not erase summarized results or imply that the payload can be shared. Test evidence stays tied to its recorded context.

## S13 · History and response snapshots

**Stage:** M1-P1 · **Requirement:** R13

**Purpose:** Reuse prior requests without confusing historical results with the live editor.

**Data and content:** Timestamp; request snapshot; environment identity; response availability; retained metadata; reopen/restore actions.

**Required states:** Historical snapshot available; Historical response unavailable; Restore while current draft dirty.

**Acceptance:** Opening history creates a separate historical view or tab. Restoring request settings requires an explicit action and does not overwrite a dirty current draft. An old response is never relabeled as a new run.

## S14 · Import and duplicate handling

**Stage:** M1-P0 · **Requirement:** R14

**Purpose:** Turn cURL or supported native/API files into inspectable requests.

**Data and content:** Detected format; parsing result; destination; request/resource preview; conflicts; warnings; import summary.

**Required states:** Import preview ready; Import parsing failed; Import duplicate detected.

**Acceptance:** Malformed input has a useful error location. Duplicate names/IDs are resolved before import and unrelated work is not overwritten silently. Initial fixtures use HTTP imports.

## S15 · Search and command overlay

**Stage:** M1-P1 · **Requirement:** R15

**Purpose:** Find requests and navigate to actions without losing the workbench.

**Data and content:** Accessible results; workspace/collection scope; type; recent requests; keyboard selection; empty/error status.

**Required states:** Accessible search results; No search results.

**Acceptance:** Search does not leak inaccessible content. Opening a result focuses its artifact; executing an action requiring review opens its flow rather than performing a hidden side effect.

## S24 · Local and Git state

**Stage:** M1-P0 · **Requirement:** R24

**Purpose:** Explain where changes live and how they reach the team's Git remote.

**Data and content:** Local artifact; repository/branch/commit when available; remote status; pending push/pull.

**Required states:** Local-only artifact; Committed but not pushed.

**Acceptance:** Local save, Git commit and Git push are separate states.

## S25 · Draft recovery

**Stage:** M1-P0 · **Requirement:** R25

**Purpose:** Preserve unsaved work across interruptions.

**Data and content:** Dirty local draft; last saved revision.

**Required states:** Recover local draft after interruption.

**Acceptance:** A recovered draft is labeled as local and unsaved until the user saves or discards it.

## S26 · Preferences, density and accessibility

**Stage:** M1-P1 · **Requirement:** R26

**Purpose:** Keep the workbench usable at target sizes and with keyboard/zoom.

**Data and content:** Theme, density, split orientation, personal panel widths, focus state, reduced-motion behavior and labels.

**Required states:** Narrow or zoomed layout; Keyboard and focus path.

**Acceptance:** At 1280×800 collapse secondary panels before squeezing code. Keyboard focus and actions remain reachable at 200% zoom;

## S27 · Protocol and automation extension map

**Stage:** M2-map · **Requirement:** R27

**Purpose:** Reserve and specify later protocol-specific and automation workflows.

**Data and content:** GraphQL/gRPC/streaming session models; schema/messages; mocks/monitors/docs/specs; current capability inventory.

**Required states:** Later protocol/automation inventory.

**Acceptance:** This is a coverage map only. Do not claim detailed feature parity or reuse HTTP Send/response states blindly for streaming/session protocols. Verify each capability before adding real controls.

## S28 · Organization and ecosystem extension map

**Stage:** M3-map · **Requirement:** R28

**Purpose:** Track remaining platform scope without inventing entitlements.

**Data and content:** Public/partner workspaces; governance; integrations; audit; billing/limits; advanced AI; org-level authority.

**Required states:** Later organization/ecosystem inventory.

**Acceptance:** Mark each capability retained/redesigned/deferred/removed and why. Build a plan-specific operation only after its permission, entitlement and audience behavior are verified.

## Golden-path coverage

| Flow | Screen coverage |
| --- | --- |
| First useful request | S01 → S14 → S02/S03 → S07/S06/S08 → S04/S05/S09 |
| Interrupted work recovery | S02 → S24/S25 |

An arrow is a task progression, not a requirement to make each family a full-page step.

## Acceptance

Use the same fixture values throughout: List orders, the four-check success result, the expired-auth scenario and `status=processing`. Do not invent timing, response size or IDs if the fixture already has them; missing metadata stays unknown. Before implementing a matrix state without a matching scenario, add a named deterministic fixture for it.

Do not count a static disabled button as an authorization implementation or a passing test badge as execution evidence.
