ARG APT_VERSION=3.0.4

FROM docker.io/library/debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2 AS apt-base
ARG APT_VERSION
RUN mv /etc/apt/sources.list.d /tmp/apt-sources.list.d \
    && if [ -f /etc/apt/sources.list ]; then mv /etc/apt/sources.list /tmp/apt-sources.list; fi \
    && mkdir /etc/apt/sources.list.d \
    && printf '%s\n' 'Types: deb' 'URIs: http://deb.debian.org/debian-security' 'Suites: trixie-security' \
        'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' \
        > /etc/apt/sources.list.d/apt-security.sources \
    && rm -rf /var/lib/apt/lists/* \
    && timeout --verbose --kill-after=10s 300s sh -ec '\
    apt-get -o Acquire::Retries=0 -o Acquire::http::Timeout=30 update \
    && apt-get -o Acquire::Retries=0 -o Acquire::http::Timeout=30 install --yes --no-install-recommends \
        "apt=${APT_VERSION}" "libapt-pkg7.0=${APT_VERSION}"' \
    && rm -rf /etc/apt/sources.list.d \
    && mv /tmp/apt-sources.list.d /etc/apt/sources.list.d \
    && if [ -f /tmp/apt-sources.list ]; then mv /tmp/apt-sources.list /etc/apt/sources.list; fi \
    && rm -rf /var/lib/apt/lists/*

FROM apt-base AS heif-builder

ARG LIBHEIF_VERSION=1.23.5
ARG LIBHEIF_SHA256=fd9036064c4432f0550d15072ddf34956a248279ee9aeaff0fba3fa0f77d8f1a
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential ca-certificates cmake curl libaom-dev libde265-dev \
        libjpeg-dev libpng-dev libx265-dev ninja-build pkg-config \
    && rm -rf /var/lib/apt/lists/* \
    && curl --fail --location --silent --show-error --retry 3 \
        "https://github.com/strukturag/libheif/releases/download/v${LIBHEIF_VERSION}/libheif-${LIBHEIF_VERSION}.tar.gz" \
        --output /tmp/libheif.tar.gz \
    && echo "${LIBHEIF_SHA256}  /tmp/libheif.tar.gz" | sha256sum --check --strict \
    && tar --extract --gzip --file /tmp/libheif.tar.gz --directory /tmp \
    && cmake -S "/tmp/libheif-${LIBHEIF_VERSION}" -B /tmp/libheif-build -G Ninja \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/opt/libheif \
        -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_TESTING=OFF \
        -DENABLE_PLUGIN_LOADING=OFF -DWITH_EXAMPLES=ON \
        -DWITH_EXAMPLE_HEIF_THUMB=OFF -DWITH_EXAMPLE_HEIF_VIEW=OFF \
        -DWITH_LIBDE265=ON -DWITH_X265=ON \
        -DWITH_AOM_DECODER=ON -DWITH_AOM_ENCODER=ON \
        -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF \
        -DWITH_LIBSHARPYUV=OFF \
    && cmake --build /tmp/libheif-build --parallel 2 \
    && cmake --install /tmp/libheif-build
RUN LD_LIBRARY_PATH=/opt/libheif/lib /opt/libheif/bin/heif-info --version \
    | grep --fixed-strings "$LIBHEIF_VERSION"

FROM docker.io/library/rust:1.100.0-trixie@sha256:e19840879045c951c905d0eaa9887f3439c62000e429963371b376bac8d38c31 AS chef
RUN cargo install cargo-chef --version 0.1.78 --locked
WORKDIR /scope

FROM chef AS planner
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY api ./api
COPY crates ./crates
COPY media-worker/Cargo.toml ./media-worker/Cargo.toml
COPY media-worker/src ./media-worker/src
COPY media-worker/tests ./media-worker/tests
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
ARG APT_VERSION
RUN mv /etc/apt/sources.list.d /tmp/apt-sources.list.d \
    && if [ -f /etc/apt/sources.list ]; then mv /etc/apt/sources.list /tmp/apt-sources.list; fi \
    && mkdir /etc/apt/sources.list.d \
    && printf '%s\n' 'Types: deb' 'URIs: http://deb.debian.org/debian-security' 'Suites: trixie-security' \
        'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' \
        > /etc/apt/sources.list.d/apt-security.sources \
    && rm -rf /var/lib/apt/lists/* \
    && timeout --verbose --kill-after=10s 300s sh -ec '\
    apt-get -o Acquire::Retries=0 -o Acquire::http::Timeout=30 update \
    && apt-get -o Acquire::Retries=0 -o Acquire::http::Timeout=30 install --yes --no-install-recommends \
        "apt=${APT_VERSION}" "libapt-pkg7.0=${APT_VERSION}"' \
    && rm -rf /etc/apt/sources.list.d \
    && mv /tmp/apt-sources.list.d /etc/apt/sources.list.d \
    && if [ -f /tmp/apt-sources.list ]; then mv /tmp/apt-sources.list /etc/apt/sources.list; fi \
    && rm -rf /var/lib/apt/lists/*

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates=20250419+deb13u1 \
        ffmpeg=7:7.1.6-0+deb13u1 \
        libaom3 libde265-0 libjpeg62-turbo libpng16-16t64 libx265-215 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=planner /scope/recipe.json recipe.json
RUN cargo chef cook --locked --release -p scope-media-worker --recipe-path recipe.json

COPY --from=heif-builder /opt/libheif /opt/libheif
ENV PATH=/opt/libheif/bin:$PATH LD_LIBRARY_PATH=/opt/libheif/lib
RUN echo /opt/libheif/lib > /etc/ld.so.conf.d/libheif.conf \
    && ldconfig

ENV SCOPE_MEDIA_HEIF_CONVERT=/opt/libheif/bin/heif-convert \
    SCOPE_MEDIA_HEIF_INFO=/opt/libheif/bin/heif-info

COPY --from=planner /scope ./
RUN cargo build --locked --release -p scope-media-worker \
    && chmod +x media-worker/tests/*.sh \
    && media-worker/tests/generate-codec-fixtures.sh /tmp/scope-media-fixtures \
    && SCOPE_MEDIA_FFMPEG=/scope/media-worker/tests/ffmpeg-many-cpus.sh \
        target/release/scope-media-worker codec-self-test /tmp/scope-media-fixtures \
    && media-worker/tests/assert-codec-output.sh /tmp/scope-media-fixtures/processed

FROM apt-base

LABEL org.opencontainers.image.source="https://github.com/scope-vcs/scope-vcs"

ARG OPENSSL_VERSION=3.5.10-1~deb13u1
ARG GLIBC_VERSION=2.41-12+deb13u6
ARG PCRE2_VERSION=10.46-1~deb13u3
ARG LIBRSVG_VERSION=2.60.0+dfsg-1+deb13u1
ARG EXPAT_VERSION=2.9.0-1~deb13u1
ARG BROTLI_VERSION=1.1.0-2+deb13u1
ARG ZLIB_VERSION=1:1.3.dfsg+really1.3.1-1+deb13u1
ARG ZSTD_VERSION=1.5.7+dfsg-1+deb13u1
ARG SHADOW_VERSION=1:4.17.4-2+deb13u1

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates=20250419+deb13u1 \
        ffmpeg=7:7.1.6-0+deb13u1 \
        libaom3 libde265-0 libjpeg62-turbo libpng16-16t64 libx265-215 \
        "libc-bin=${GLIBC_VERSION}" \
        "libc6=${GLIBC_VERSION}" \
        "libssl3t64=${OPENSSL_VERSION}" \
        "openssl=${OPENSSL_VERSION}" \
        "openssl-provider-legacy=${OPENSSL_VERSION}" \
        "libpcre2-8-0=${PCRE2_VERSION}" \
        "librsvg2-2=${LIBRSVG_VERSION}" \
        "libexpat1=${EXPAT_VERSION}" \
        "libbrotli1=${BROTLI_VERSION}" \
        "zlib1g=${ZLIB_VERSION}" \
        "libzstd1=${ZSTD_VERSION}" \
        "login.defs=${SHADOW_VERSION}" \
        "passwd=${SHADOW_VERSION}" \
    && rm -rf /var/lib/apt/lists/* \
    && echo /opt/libheif/lib > /etc/ld.so.conf.d/libheif.conf \
    && mkdir -p /tmp/scope-media-worker /scope/licenses \
    && chown 65532:65532 /tmp/scope-media-worker

COPY --from=build /scope/target/release/scope-media-worker /usr/local/bin/scope-media-worker
COPY --from=heif-builder /opt/libheif /opt/libheif
COPY --from=heif-builder /tmp/libheif.tar.gz /scope/licenses/libheif-1.23.5.tar.gz
COPY --from=heif-builder /tmp/libheif-1.23.5/COPYING /scope/licenses/libheif-COPYING
COPY --from=heif-builder /tmp/libheif-1.23.5/examples/COPYING /scope/licenses/libheif-examples-COPYING
COPY LICENSE NOTICE legal/third-party-rust.txt /scope/licenses/
COPY media-worker/CODEC-NOTICE.md /scope/licenses/
COPY media-worker/Dockerfile /scope/licenses/libheif-build.Dockerfile

RUN ldconfig

ENV SCOPE_MEDIA_SCRATCH_DIR=/tmp/scope-media-worker \
    SCOPE_MEDIA_HEIF_CONVERT=/opt/libheif/bin/heif-convert \
    SCOPE_MEDIA_HEIF_INFO=/opt/libheif/bin/heif-info \
    PATH=/opt/libheif/bin:$PATH \
    LD_LIBRARY_PATH=/opt/libheif/lib
RUN heif-info --version | grep --fixed-strings '1.23.5' \
    && heif-convert --version | grep --fixed-strings '1.23.5' \
    && ffmpeg -version | grep --fixed-strings '7.1.6' \
    && ! dpkg-query --show libheif1 >/dev/null 2>&1
EXPOSE 8080
VOLUME ["/tmp/scope-media-worker"]
USER 65532:65532
ARG SCOPE_ANALYTICS_RELEASE
ENV SCOPE_ANALYTICS_RELEASE=$SCOPE_ANALYTICS_RELEASE
ENTRYPOINT ["/usr/local/bin/scope-media-worker"]
