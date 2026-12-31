# W1GIV: web app + Node API + nightly LoTW sync, signing through tqsllib (tqsl-crq), no TQSL GUI. The image also holds
# the Rust server and its Leptos pages (/next/), used only with W1GIV_SERVER=rust (scripts/w1giv-start.sh).

# ── tqsl-crq helper: built against tqsllib from the distro's trustedqsl package ─────────────────
FROM node:24-trixie-slim AS native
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

# ── Rust: built on the machine that builds (never emulated), cross-compiled for the image's platform ──────────────
FROM --platform=$BUILDPLATFORM rust:1.100.0-slim-trixie AS rust-base
WORKDIR /src

# the Rust server, dependencies in their own layer (built against empty crates) so a source change does not redo them
FROM rust-base AS rust-server
ARG TARGETARCH
RUN set -eux; \
    case "$TARGETARCH" in \
      amd64) t=x86_64-unknown-linux-gnu; gnu=x86_64-linux-gnu; pkg=gcc-x86-64-linux-gnu ;; \
      arm64) t=aarch64-unknown-linux-gnu; gnu=aarch64-linux-gnu; pkg=gcc-aarch64-linux-gnu ;; \
      *) echo "no Rust build for $TARGETARCH"; exit 1 ;; \
    esac; \
    command -v "$gnu-gcc" || { apt-get update; apt-get install -y --no-install-recommends "$pkg" "libc6-dev-$TARGETARCH-cross"; rm -rf /var/lib/apt/lists/*; }; \
    rustup target add "$t"; \
    v=$(echo "$t" | tr - _); V=$(echo "$v" | tr a-z A-Z); \
    printf 'export T=%s CC_%s=%s-gcc CARGO_TARGET_%s_LINKER=%s-gcc\n' "$t" "$v" "$gnu" "$V" "$gnu" > /cross.env
COPY rust/.cargo ./rust/.cargo
COPY rust/Cargo.toml rust/Cargo.lock ./rust/
COPY rust/crates/core/Cargo.toml ./rust/crates/core/
COPY rust/crates/server/Cargo.toml ./rust/crates/server/
COPY rust/crates/station/Cargo.toml ./rust/crates/station/
COPY rust/crates/web/Cargo.toml ./rust/crates/web/
RUN set -eux; . /cross.env; cd rust; \
    for c in core server station web; do mkdir -p crates/$c/src; : > crates/$c/src/lib.rs; done; \
    echo 'fn main() {}' > crates/server/src/main.rs; echo 'fn main() {}' > crates/web/src/main.rs; echo 'fn main() {}' > crates/station/src/main.rs; \
    cargo build --release --locked -p w1giv-server --target "$T"
COPY rust/crates/core ./rust/crates/core
COPY rust/crates/server ./rust/crates/server
RUN set -eux; . /cross.env; cd rust; \
    touch crates/core/src/lib.rs crates/server/src/lib.rs crates/server/src/main.rs; \
    cargo build --release --locked -p w1giv-server --target "$T"; \
    cp "target/$T/release/w1giv-server" /w1giv-server

# the licenses of every Rust crate that ships (server, web, station); stops the build on one without its notice
FROM --platform=$BUILDPLATFORM node:24-trixie-slim AS node-tool
FROM rust-base AS rust-notices
COPY --from=node-tool /usr/local/bin/node /usr/local/bin/node
COPY rust ./rust
COPY scripts/rust-notices.mjs ./scripts/
COPY notices/rust ./notices/rust
RUN node scripts/rust-notices.mjs --out /rust-notices.txt

# ── app build ───────────────────────────────────────────────────────────────────────────────────
FROM node:24-trixie-slim AS build
RUN corepack enable
WORKDIR /app
COPY package.json yarn.lock .yarnrc.yml ./
RUN yarn install --immutable
COPY tsconfig.json ./
COPY src/ ./src/
COPY web/ ./web/
COPY scripts/notices.mjs scripts/check-esbuild.mjs ./scripts/
COPY notices/ ./notices/
# THIRD_PARTY_NOTICES.txt: the server's dependencies, what the web bundle pulled in, the stylesheet, Node, TrustedQSL,
# the map data, the maths ported into the Rust programs and the Rust crates, served at /licenses
COPY --from=rust-notices /rust-notices.txt /tmp/rust-notices.txt
RUN yarn build \
  && node scripts/notices.mjs --out THIRD_PARTY_NOTICES.txt --meta web/dist/meta.json --pkg stylesheet --node --extra notices/trustedqsl-2.8.1.txt --extra notices/data.txt --extra notices/ported.txt --extra /tmp/rust-notices.txt \
  && cp node_modules/stylesheet/dist/stylesheet.css /tmp/stylesheet.css \
  && rm web/dist/meta.json \
  && yarn workspaces focus --production

# ── the Leptos pages, served by the Rust server at /next/ ───────────────────────────────────────
FROM rust-base AS rust-web
ARG BUILDARCH
# small for the browser: no symbol names (most of an unstripped build), optimised for size
ENV CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_OPT_LEVEL=s
ARG TRUNK_VERSION=0.22.2
ARG TRUNK_SHA256_AMD64=26fca8a9952e46cd7d8b8b9a2e2c1786c090fc14b8e10b6678ab4d0f9f1a385f
ARG TRUNK_SHA256_ARM64=be7b50f2d24e9cfbaea5551be2abf3fbabac10412113213a8efe94448e514414
# the version of the wasm-bindgen crate in rust/Cargo.lock
ARG WASM_BINDGEN_VERSION=0.2.130
ARG WASM_BINDGEN_SHA256_AMD64=9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f
ARG WASM_BINDGEN_SHA256_ARM64=99ffc93ce80081b91632e2b539b782821a8f3439ab0fddc645287462b2f55d3d
RUN set -eux; \
    case "$BUILDARCH" in \
      amd64) a=x86_64; t=$TRUNK_SHA256_AMD64; w=$WASM_BINDGEN_SHA256_AMD64 ;; \
      arm64) a=aarch64; t=$TRUNK_SHA256_ARM64; w=$WASM_BINDGEN_SHA256_ARM64 ;; \
      *) echo "no trunk for $BUILDARCH"; exit 1 ;; \
    esac; \
    apt-get update; apt-get install -y --no-install-recommends curl ca-certificates; rm -rf /var/lib/apt/lists/*; \
    curl -fsSLo /tmp/trunk.tgz "https://github.com/trunk-rs/trunk/releases/download/v$TRUNK_VERSION/trunk-$a-unknown-linux-gnu.tar.gz"; \
    echo "$t  /tmp/trunk.tgz" | sha256sum -c -; \
    tar xzf /tmp/trunk.tgz -C /usr/local/bin trunk; \
    wb="wasm-bindgen-$WASM_BINDGEN_VERSION-$a-unknown-linux-musl"; \
    curl -fsSLo /tmp/wb.tgz "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$WASM_BINDGEN_VERSION/$wb.tar.gz"; \
    echo "$w  /tmp/wb.tgz" | sha256sum -c -; \
    tar xzf /tmp/wb.tgz -C /usr/local/bin --strip-components=1 "$wb/wasm-bindgen"; \
    rm /tmp/trunk.tgz /tmp/wb.tgz; \
    rustup target add wasm32-unknown-unknown
COPY rust/Cargo.toml rust/Cargo.lock ./rust/
COPY rust/crates/core/Cargo.toml ./rust/crates/core/
COPY rust/crates/server/Cargo.toml ./rust/crates/server/
COPY rust/crates/station/Cargo.toml ./rust/crates/station/
COPY rust/crates/web/Cargo.toml ./rust/crates/web/
RUN set -eux; cd rust; \
    for c in core server station web; do mkdir -p crates/$c/src; : > crates/$c/src/lib.rs; done; \
    echo 'fn main() {}' > crates/server/src/main.rs; echo 'fn main() {}' > crates/web/src/main.rs; echo 'fn main() {}' > crates/station/src/main.rs; \
    cargo build --release --locked -p w1giv-web --target wasm32-unknown-unknown; \
    rm crates/web/src/lib.rs
COPY rust/crates/core ./rust/crates/core
COPY rust/crates/web ./rust/crates/web
COPY package.json ./
COPY web/src/styles.css ./web/src/
COPY web/public/maps ./web/public/maps
COPY --from=build /tmp/stylesheet.css ./node_modules/stylesheet/dist/stylesheet.css
RUN set -eux; cd rust/crates/web; touch ../core/src/lib.rs src/main.rs; \
    trunk build --release --locked --dist /next && rm -f /next/.trunk-lock

# ── runtime ─────────────────────────────────────────────────────────────────────────────────────
FROM node:24-trixie-slim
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
COPY --from=rust-server /w1giv-server /usr/local/bin/w1giv-server
COPY --from=rust-web /next ./web/next
COPY --chmod=755 scripts/w1giv-start.sh /usr/local/bin/w1giv-start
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
CMD ["w1giv-start"]
