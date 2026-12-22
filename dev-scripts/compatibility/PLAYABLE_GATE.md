# Strict release evidence (opt-in)

The baseline compatibility matrix is an observation tool. Do not use its green
summary, a selected manifest ID, a successful download or a changing screen as
a release's gameplay verdict. This standalone checker changes no existing
matrix behavior and does not download or launch anything.

## Future trusted runner connection

1. Use a maintainer-controlled, explicitly selected workflow and exact code
   SHA. Stage an authorized copy privately. The manifest and historical
   artifact links are not authorization. Keep reference identity pins separate
   from the staged input. Use a nonempty JSON plan mapping each selected case
   ID to its exact `bundle_id`, `version`, `build` and lowercase package
   `sha256`. Give distinct versions or editions distinct case IDs.
2. On the same immutable staged file that would be passed to the emulator,
   run `fixture_identity.py` with all four pins from that trusted plan.
   Save its JSON report, then run:

       python3 dev-scripts/compatibility/playable_release_gate.py preflight PLAN CASE_ID IDENTITY_REPORT

   Do not run the emulator unless the identity check and preflight both exit
   zero. With a missing or mismatched fixture, stop before launch. Never
   substitute another version or fall back to a URL in the historical matrix.
3. Use the project's tap script and require touch delivery, nonblank frame
   content and frame change. Keep a screenshot of the menu, the first scene
   where the player can act, and the state after a deliberate in-game action.
   For a before/after fix comparison, use the same staged copy, backend,
   options and clean save state. Retain strict headless/TestApp and inspect
   their diagnostics independently. Keep screenshots and logs in permitted
   Actions artifacts, not the repo. Never upload the staged file itself.
4. Prepare one aggregate JSON with exactly the case IDs in the plan. Each
   record has `identity_report`, the diagnostic `result` (including its
   summary's `visual_outcome` and `visual_signals`), the actually enforced
   `required_checks` (`touch_delivery`, `frame_content`, `frame_change`
   all true), and `review_frames` (`menu`, `in_game`, `after_input`: names
   of three distinct visible captures from that run).

       python3 dev-scripts/compatibility/playable_release_gate.py evaluate PLAN EVIDENCE

   Exit 1 means blocked. Exit 3 means evidence is ready for human review,
   not playable. Do not turn it into a green gameplay check. The checker
   validates records from the trusted adapter. It does not verify provenance,
   decode screenshots, or take attestations of human review from a result.
5. In the review, inspect the actual screenshots and input trace. Confirm
   that the specific in-game action changed a controllable game state,
   rather than just triggering a logo, animation, loading screen or overlay.
   Keep the human verdict separate and tie it to the CI run, fixture identity,
   device/backend, and artifact. A hosted software adapter is not proof on a
   reported physical GPU. No issue should close based on this checker alone.

This change exercises the CLI only with synthetic records in GitHub Actions.
It does not integrate the staging adapter or test real games.
