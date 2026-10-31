# Funnel installers, for installing from Docker Hub (the app itself runs on
# the desktop, not in a container). Built by .github/workflows/dockerhub.yml
# from a context folder holding `dist/` (the release zips) and `install.sh`.
FROM busybox:1.36

ARG VERSION=0.0.0
ARG CHANNEL=stable

LABEL org.opencontainers.image.title="Funnel installers" \
      org.opencontainers.image.description="Funnel desktop API client (gRPC, REST, WebSocket): macOS and Windows installers" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.authors="Imam Hidayat" \
      org.opencontainers.image.url="https://funnel.app" \
      org.opencontainers.image.licenses="MIT"

ENV FUNNEL_VERSION=${VERSION} \
    FUNNEL_CHANNEL=${CHANNEL}

COPY dist/ /funnel/
COPY --chmod=755 install.sh /usr/local/bin/funnel-install

ENTRYPOINT ["/usr/local/bin/funnel-install"]
CMD ["all"]
