# The tpl3k image (#246): Alpine with Git (Git sources) and a shell (hooks), and the static musl
# binary of the release. Its context is made by `mise run docker:image`, not this folder.
FROM alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
# The mounted project belongs to another user: Git would refuse it ("dubious ownership"). Only
# it: elsewhere, Git's check stays (CVE-2022-24765).
# `apk upgrade`: the fixes Alpine published since its base image (Trivy would fail on them).
RUN apk upgrade --no-cache && apk add --no-cache git \
    && git config --system --add safe.directory /project
ARG TARGETARCH
COPY ${TARGETARCH}/tpl3k /usr/local/bin/tpl3k
# Any user (`--user "$(id -u):$(id -g)"`, so that the files are yours) has a home for Git
# sources' cache.
ENV HOME=/tmp
WORKDIR /project
ENTRYPOINT ["tpl3k"]
LABEL org.opencontainers.image.source=https://github.com/pa-decarvalho/tpl3k
