# W1GIV: web app + Node API + nightly LoTW sync, signing through tqsllib (tqsl-crq), no TQSL GUI.

# ── tqsl-crq helper: built against tqsllib from the distro's trustedqsl package ─────────────────
FROM node:26-trixie-slim AS native
ARG TQSL_VERSION=2.8.1
ARG TQSL_SHA256=fed1ccb7b4cdf22ece32aa6e9b58c2245af1ad0b77483e3466b693af2c57e7a6
RUN apt-get update && apt-get install -y --no-install-recommends trustedqsl g++ curl ca-certificates \
  && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# Headers only: the library itself is the packaged /usr/lib/trustedqsl/libtqsllib.so.
RUN curl -fsSLo tqsl.tar.gz https://deb.debian.org/debian/pool/main/t/trustedqsl/trustedqsl_${TQSL_VERSION}.orig.tar.gz \
  && echo "${TQSL_SHA256}  tqsl.tar.gz" | sha256sum -c - \
  && tar xzf tqsl.tar.gz --wildcards '*/src/*.h' && mv tqsl-*/src include
COPY native/tqsl-crq.cpp .
RUN g++ -O2 -Wall -Iinclude -o tqsl-crq tqsl-crq.cpp -L/usr/lib/trustedqsl -ltqsllib -Wl,-rpath,/usr/lib/trustedqsl

# ── app build ───────────────────────────────────────────────────────────────────────────────────
FROM node:26-trixie-slim AS build
RUN corepack enable
WORKDIR /app
COPY package.json yarn.lock .yarnrc.yml ./
RUN yarn install --immutable
COPY tsconfig.json ./
COPY src/ ./src/
COPY web/ ./web/
COPY scripts/notices.mjs ./scripts/
COPY notices/ ./notices/
# THIRD_PARTY_NOTICES.txt: the server's dependencies, what the web bundle pulled in, the fonts, Node, TrustedQSL and the
# map data, served at /licenses
RUN yarn build \
  && node scripts/notices.mjs --out THIRD_PARTY_NOTICES.txt --meta web/dist/meta.json --pkg @fontsource/inter \
     --pkg @fontsource/jetbrains-mono --node --extra notices/trustedqsl-2.8.1.txt --extra notices/data.txt \
  && rm web/dist/meta.json \
  && yarn workspaces focus --production

# ── runtime ─────────────────────────────────────────────────────────────────────────────────────
FROM node:26-trixie-slim
ARG W1GIV_VERSION=0.0.0
ARG W1GIV_COMMIT=
LABEL org.opencontainers.image.title="W1GIV" \
      org.opencontainers.image.description="Self-hosted ham station manager: logbook, LoTW, QRZ, Club Log, FT8 through WSJT-X" \
      org.opencontainers.image.source="https://github.com/gemivnet/W1GIV" \
      org.opencontainers.image.url="https://github.com/gemivnet/W1GIV" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.version="${W1GIV_VERSION}" \
      org.opencontainers.image.revision="${W1GIV_COMMIT}"
# Debian's security updates (the base image can be older than them), and no npm, corepack or yarn: the server only
# runs node, and npm's own bundled packages were most of the image's known vulnerabilities.
RUN apt-get update && apt-get upgrade -y && apt-get install -y --no-install-recommends trustedqsl ca-certificates tzdata \
  && rm -rf /var/lib/apt/lists/* \
  && rm -rf /usr/local/lib/node_modules /usr/local/bin/npm /usr/local/bin/npx /usr/local/bin/corepack \
     /usr/local/bin/yarn /usr/local/bin/yarnpkg /opt/yarn-v*
COPY --from=native /src/tqsl-crq /usr/local/bin/tqsl-crq
WORKDIR /app
COPY --from=build /app/node_modules ./node_modules
COPY --from=build /app/dist ./dist
COPY --from=build /app/web/dist ./web/dist
COPY --from=build /app/THIRD_PARTY_NOTICES.txt ./
COPY package.json stations.example.yaml LICENSE LICENSE-EXCEPTION.txt ./
# /data owned by node in the image, so a new named volume starts writable (Docker copies the ownership into it)
RUN ln -s /app/dist/cli.js /usr/local/bin/w1giv && chmod +x /app/dist/cli.js && mkdir -p /data && chown node:node /data
# W1GIV_SUPERVISED: the container restarts the server when it exits, so Settings may offer Restart
ENV NODE_ENV=production W1GIV_DATA=/data TQSLDIR=/data/tqsl PORT=8080 HOST=0.0.0.0 W1GIV_SUPERVISED=1 \
    W1GIV_COMMIT=${W1GIV_COMMIT}
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD node -e "fetch('http://127.0.0.1:8080/healthz').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"
USER node
CMD ["node", "dist/cli.js", "serve"]
