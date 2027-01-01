# Signed standalone rollback contract (private release candidate)

> Integration status: the exact-pair signed standalone CLI, backend local nonce/immutable snapshot, browser client and negative API/DOM fixtures are now integrated in the unpublished 1.3.0 rollback candidate. Initial legacy migration rollback is still trusted local-only. Native/package adapters and real hardware/signing release gates remain blocked.

The signed standalone OTA protocol retains its existing signed lineage, config
preservation, exclusive transaction lock and durable recovery journal. This
successor adds an exact-version contract for a future owner-confirmed UI.

* `--rollback-check` returns exactly `PREVIOUS CURRENT` on stdout only if the
  live process, installed assets and retained signed source/target digests match,
  the protocol marker is present, and the retained/current config indices agree.
  It uses a private ephemeral scratch directory, does not contact the Monitor's
  own HTTP endpoint (avoids the request worker deadlock), performs no network
  fetch and does not change installed/persistent state. Nonzero means no safe
  rollback indication, not permission to guess a version.
* `--rollback EXACT_CURRENT EXACT_PREVIOUS` is the web executor contract. The
  actual rollback verifies installed/live lineage, config, authenticated local
  health, exact requested and retained version pair; it repeats the proofs and
  version binding under the exclusive lock before journaling or service stop.
  Unknown, unsigned, missing, stale or mismatched sources fail closed. The
  retained previous signed assets are restored with the existing journal and
  full post-rollback health checks. A successful start request is not proof of
  successful rollback; the UI must observe the exact previous live version.
* No-argument `--rollback` retains compatibility for trusted local SSH use,
  not web dispatch. `--recover` retains journal recovery. The initial 1.2.30
  migration bootstrap cannot be rolled back through this repeatable web
  contract; use the independently trusted bootstrap recovery path.
* An owner config/auth change since the retained transaction makes rollback
  ineligible rather than overwriting newer credentials or configuration.
  Recovery requires explicit review in that case.

The backend must bind its confirmation nonce to the exact current/previous
pair and immutable verified updater bytes. It must not expose arbitrary
commands or use no-argument rollback. Existing authorization/local proof
must apply; the prior signed update and UI protocol cannot be assumed to
provide this new capability unless the exact updater supports it.

Only offline fixture signing and synthetic process/HTTP mocks were used. This
is not hardware validation or publication approval. The production signer,
legacy trust bootstrap, live power-interruption test, owner-approved router
verification and package-manager/native adapter gates remain separate.
