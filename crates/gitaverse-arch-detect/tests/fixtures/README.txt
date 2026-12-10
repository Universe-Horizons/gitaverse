Fixtures of gitaverse-arch-detect.

These directories are data: small source trees the detectors read. Nothing here is built or run.
The nested Cargo.toml files belong to the fixtures, not to the Gitaverse workspace.

polyglot/v1, polyglot/v2, polyglot/v3
  Three whole versions of one repository called shop (each is a full tree).
  v1: Express API with Postgres and Prisma, a legacy mailer, a shared package, CI.
  v2: adds a Redis queue, a BullMQ worker and SendGrid.
  v3: adds Stripe checkout and webhook, a Payment entity, a fly.toml, a deploy workflow
  with staging and production and a production compose overlay; removes the mailer;
  moves Postgres from 15 to 16.
  They give the golden models, the golden diagrams and the change-over-time tests.

cargo-mini
  A Cargo workspace of four crates: an axum app, a clap command line, a library and a
  tool binary behind a feature.

pnpm-mini
  A pnpm workspace with a Next web app, a Fastify API and a UI library.

truth.json
  Each fixture has one. It lists what a correct reading must find and what it must not
  report. These files are written by hand, not generated from the detectors.

Every environment variable value in these trees contains the marker word
placeholder-value. Tests assert that the marker never appears in a model, an export or a
prompt. No file holds a real credential.
