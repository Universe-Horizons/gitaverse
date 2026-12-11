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

py-mini
  A FastAPI service with SQLAlchemy models and a Celery worker in one Python package
  (pyproject.toml and requirements.txt), a Dockerfile, a compose file with postgres and
  redis, boto3 use of S3, and one SQL migration that creates the table of the model Order:
  the model and its migration are one entity.

go-mini
  A Go module with two commands: cmd/server (gin, a Postgres driver) and cmd/cli (cobra),
  and a Dockerfile that starts the server.

jvm-mini
  A Maven multi-module project: an API module with Spring Web and a Stripe client, a worker
  module with Spring AMQP, and a shared library.

dotnet-mini
  A .NET solution with a web project (SendGrid), a worker project and a class library.

infra-mini
  Infrastructure and CI only: Kubernetes manifests with a kustomize base and staging and
  production overlays (a deployment, a cron job, a service, an ingress), a Helm chart with
  a Bitnami postgresql dependency, Terraform for two environments (a database, a bucket, a
  queue, an ECS service), a SAM template (a function and a table) and a GitLab pipeline
  whose production deploy is started by hand.

truth.json
  Each fixture has one. It lists what a correct reading must find and what it must not
  report. These files are written by hand, not generated from the detectors.

Every environment variable value in these trees contains the marker word
placeholder-value. Tests assert that the marker never appears in a model, an export or a
prompt. No file holds a real credential.
