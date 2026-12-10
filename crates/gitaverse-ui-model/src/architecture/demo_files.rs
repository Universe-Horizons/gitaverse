//! The text of the files the demo repository's evidence cites, so that its evidence rows open on
//! real lines without a bridge.
//!
//! The files are written by hand to fit the demo model: the lines an evidence cites hold what
//! its `matched` says. No file holds the value of an environment variable: the compose file
//! lists names only, and `.env.example` is written as the core returns an env file, `NAME=` and
//! nothing after the sign.

use super::Excerpt;

/// Lines of context before and after the cited lines (as the core's excerpt has).
const CONTEXT_LINES: u32 = 3;

/// The demo's env file, names only, one per line in the order of the model's list.
pub const DEMO_ENV_FILE: &str = ".env.example";

const COMPOSE_YML: &str = r#"services:
  web:
    ports: ["8080:8080"]
    environment:
      - API_URL
  api:
    build: ./services/api
    ports: ["3000:3000"]
    env_file: .env.example
    environment:
      - REDIS_URL
      - S3_BUCKET
  worker:
    build: ./services/worker
    command: node dist/index.js
    depends_on: [db, mq]
    environment: [REDIS_URL, AMQP_URL, S3_BUCKET]
    restart: unless-stopped
  db:
    image: postgres:16
    volumes: ["dbdata:/var/lib/postgresql/data"]
  redis:
    image: redis:7.4
  mq:
    image: rabbitmq:3.13
volumes:
  dbdata:
"#;

const ENV_EXAMPLE: &str = "AMQP_URL=
API_URL=
DATABASE_URL=
REDIS_URL=
S3_BUCKET=
SENDGRID_API_KEY=
STRIPE_SECRET_KEY=
STRIPE_WEBHOOK_SECRET=
";

const CI_YML: &str = r"name: CI
on:
  pull_request:
  push:
    branches: [main]
jobs:
  # lint, test and build run side by side
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: npm run lint
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: npm test
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: npm run build
";

const DEPLOY_YML: &str = r#"name: Deploy
on:
  push: { tags: ["v*"] }
  # or by hand from the Actions tab
  workflow_dispatch:
jobs:
  # the images first, then staging, then production after an approval
  build-image:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: docker build -t shop .
      - run: docker push shop
  deploy-staging:
    needs: build-image
    runs-on: ubuntu-latest
    steps: [{ run: ./scripts/deploy.sh staging }]
    environment: staging
    timeout-minutes: 15
    # production waits for an approval
    # (set on the environment)
  deploy-production:
    needs: deploy-staging
    runs-on: ubuntu-latest
    steps:
      - run: ./scripts/deploy.sh production
    environment: production
"#;

const SCHEMA_PRISMA: &str = r#"generator client {
  provider = "prisma-client-js"
}

datasource db {
  provider = "postgresql"
  url      = env("DATABASE_URL")
}

model User {
  id     String  @id
  email  String  @unique
  name   String
  orders Order[]
}

// an order and what it holds
model Order {
  id        String      @id
  total     Int
  status    String
  createdAt DateTime
  userId    String
  user      User        @relation(fields: [userId], references: [id])
}

// one line of an order
model OrderItem {
  id        String  @id
  quantity  Int
  orderId   String
  productId String
  order     Order   @relation(fields: [orderId], references: [id])
  product   Product @relation(fields: [productId], references: [id])
}

// what the shop sells
model Product {
  id    String      @id
  name  String
  price Int
  items OrderItem[]
}
"#;

const FLY_TOML: &str = r#"app = "shop-api"
primary_region = "ams"

[http_service]
  internal_port = 3000
  force_https = true
"#;

const ROOT_PACKAGE: &str = r#"{
  "name": "shop",
  "private": true,
  "workspaces": ["apps/*", "packages/*", "services/*", "tools/*"],
  "scripts": {
    "lint": "eslint .",
    "build": "turbo run build"
  }
}
"#;

const WEB_PACKAGE: &str = r#"{
  "name": "@shop/web",
  "private": true,
  "scripts": {
    "dev": "next dev",
    "build": "next build"
  },
  "dependencies": {
    "next": "14.2.3",
    "@shop/api-client": "workspace:*",
    "@shop/types": "workspace:*",
    "react": "18.3.1"
  }
}
"#;

const API_PACKAGE_NOW: &str = r#"{
  "name": "@shop/api",
  "private": true,
  "scripts": {
    "build": "tsc",
    "start": "node dist/server.js"
  },
  "dependencies": {
    "express": "4.19.2",
    "@shop/db": "workspace:*",
    "@shop/types": "workspace:*",
    "amqplib": "0.10.4",
    "@prisma/client": "5.14.0",
    "@aws-sdk/client-s3": "3.577.0",
    "@sendgrid/mail": "8.1.3",
    "pino": "9.1.0",
    "stripe": "15.8.0",
    "zod": "3.23.8"
  },
  "devDependencies": { "@shop/test-utils": "workspace:*" }
}
"#;

const API_PACKAGE_BASELINE: &str = r#"{
  "name": "@shop/api",
  "private": true,
  "scripts": {
    "build": "tsc",
    "start": "node dist/server.js"
  },
  "dependencies": {
    "express": "4.19.2",
    "@shop/db": "workspace:*",
    "@shop/types": "workspace:*",
    "amqplib": "0.10.4",
    "@prisma/client": "5.14.0",
    "@aws-sdk/client-s3": "3.577.0",
    "mailgun.js": "10.2.1",
    "pino": "9.1.0",
    "stripe": "15.8.0",
    "zod": "3.23.8"
  },
  "devDependencies": { "@shop/test-utils": "workspace:*" }
}
"#;

const WORKER_PACKAGE: &str = r#"{
  "name": "@shop/worker",
  "private": true,
  "scripts": {
    "build": "tsc",
    "start": "node dist/index.js"
  },
  "dependencies": {
    "@shop/db": "workspace:*",
    "@aws-sdk/client-s3": "3.577.0",
    "bullmq": "5.7.8",
    "ioredis": "5.4.1"
  }
}
"#;

const API_CLIENT_PACKAGE: &str = r#"{
  "name": "@shop/api-client",
  "private": true,
  "main": "dist/index.js",
  "dependencies": {
    "@shop/types": "workspace:*"
  }
}
"#;

const DB_PACKAGE: &str = r#"{
  "name": "@shop/db",
  "private": true,
  "main": "dist/index.js",
  "dependencies": {
    "@shop/types": "workspace:*"
  }
}
"#;

const TYPES_PACKAGE: &str = r#"{
  "name": "@shop/types",
  "private": true,
  "main": "dist/index.js",
  "types": "dist/index.d.ts"
}
"#;

const TEST_UTILS_PACKAGE: &str = r#"{
  "name": "@shop/test-utils",
  "private": true,
  "main": "dist/index.js"
}
"#;

const API_DOCKERFILE: &str = r#"FROM node:20-alpine
WORKDIR /app
EXPOSE 3000
CMD ["node", "dist/server.js"]
"#;

const AUTH_ROUTES: &str = r#"import { Router } from "express";
import { login } from "../auth";
import { schema } from "../schemas";

export const auth = Router();

// Signs a customer in and returns a session
auth.post("/login", async (req, res) => {
  const session = await login(schema.parse(req.body));
  res.json(session);
});
"#;

const ORDER_ROUTES: &str = r#"import { Router } from "express";
import { checkout, listOrders } from "../orders";
import { requireUser } from "../auth";

export const orders = Router();
orders.get("/orders", requireUser, async (req, res) => {
  res.json(await listOrders(req.user.id));
});

// Takes the cart, stores the order and queues its events
// (the worker does the rest)
// Answers 201 with the new order
// `items` is checked by the schema
orders.post("/checkout", requireUser, async (req, res) => {
  const order = await checkout(req.user.id, req.body.items);
  res.status(201).json(order);
});
"#;

const WEBHOOK_ROUTES: &str = r#"import { Router } from "express";
import { stripe } from "../stripe";
import { handleEvent } from "../events";

export const webhooks = Router();

// Stripe signs every call; the body is checked before it is used
webhooks.post("/webhooks/stripe", async (req, res) => {
  const event = stripe.webhooks.constructEvent(req.body, req.header("stripe-signature"), webhookSecret());
  await handleEvent(event);
  res.sendStatus(200);
});
"#;

const WORKER_INDEX: &str = r#"import { Worker } from "bullmq";
import { connection } from "./connection";
import { handleOrder } from "./orders";

new Worker("order-events", handleOrder, { connection });
"#;

const WORKER_THUMBNAILS: &str = r#"import sharp from "sharp";

import { S3Client, PutObjectCommand } from "@aws-sdk/client-s3";

const s3 = new S3Client({});

export async function thumbnail(key: string, body: Buffer) {
  const small = await sharp(body).resize(320).toBuffer();
  await s3.send(new PutObjectCommand({ Bucket: process.env.S3_BUCKET, Key: key, Body: small }));
}
"#;

/// The text of the demo repository's file at `path`: the file as it is today, or, with
/// `baseline`, as it was 30 days back where a removed part cites it (the API's package file,
/// which listed the old email service); any other file is the same in both. `None` for a path
/// the demo has no text for.
#[must_use]
pub fn demo_file(path: &str, baseline: bool) -> Option<&'static str> {
    Some(match path {
        "docker-compose.yml" => COMPOSE_YML,
        ".env.example" => ENV_EXAMPLE,
        ".github/workflows/ci.yml" => CI_YML,
        ".github/workflows/deploy.yml" => DEPLOY_YML,
        "services/api/prisma/schema.prisma" => SCHEMA_PRISMA,
        "fly.toml" => FLY_TOML,
        "package.json" => ROOT_PACKAGE,
        "apps/web/package.json" => WEB_PACKAGE,
        "services/api/package.json" if baseline => API_PACKAGE_BASELINE,
        "services/api/package.json" => API_PACKAGE_NOW,
        "services/worker/package.json" => WORKER_PACKAGE,
        "packages/api-client/package.json" => API_CLIENT_PACKAGE,
        "packages/db/package.json" => DB_PACKAGE,
        "packages/types/package.json" => TYPES_PACKAGE,
        "tools/test-utils/package.json" => TEST_UTILS_PACKAGE,
        "services/api/Dockerfile" => API_DOCKERFILE,
        "services/api/src/routes/auth.ts" => AUTH_ROUTES,
        "services/api/src/routes/orders.ts" => ORDER_ROUTES,
        "services/api/src/routes/webhooks.ts" => WEBHOOK_ROUTES,
        "services/worker/src/index.ts" => WORKER_INDEX,
        "services/worker/src/thumbnails.ts" => WORKER_THUMBNAILS,
        _ => return None,
    })
}

/// The excerpt of the demo's file `path`: lines `start` (1-based) to `start + lines - 1` with
/// three lines of context on each side, clamped to the file as the core's excerpt is. It is
/// `masked` for a file whose name starts with `.env`. `None` for a path the demo has no text
/// for. Pure: the same inputs give the same excerpt.
#[must_use]
pub fn demo_excerpt(path: &str, start: u32, lines: u32, baseline: bool) -> Option<Excerpt> {
    let text = demo_file(path, baseline)?;
    let name = path.rsplit('/').next().unwrap_or(path);
    let all: Vec<&str> = text.lines().collect();
    let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
    let cited_start = start.max(1).min(total.max(1));
    let cited_end = start.max(1).saturating_add(lines.max(1) - 1).min(total);
    let cited_lines = if total == 0 || cited_end < cited_start {
        0
    } else {
        cited_end - cited_start + 1
    };
    let first_line = cited_start.saturating_sub(CONTEXT_LINES).max(1);
    let last_line = if cited_lines == 0 {
        total.min(cited_start.saturating_add(CONTEXT_LINES))
    } else {
        total.min(cited_end.saturating_add(CONTEXT_LINES))
    };
    let shown = all
        .iter()
        .skip(usize::try_from(first_line - 1).unwrap_or(usize::MAX))
        .take(usize::try_from(last_line.saturating_sub(first_line - 1)).unwrap_or(usize::MAX))
        .map(|l| (*l).to_owned())
        .collect();
    Some(Excerpt {
        path: path.to_owned(),
        first_line,
        lines: shown,
        cited_start,
        cited_lines,
        masked: name.starts_with(".env"),
    })
}

#[cfg(test)]
#[path = "demo_files_tests.rs"]
mod tests;
