# syntax=docker/dockerfile:1

FROM rust:1.100.1-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock LICENSE-MIT LICENSE-APACHE ./
COPY crates crates
COPY tools tools
COPY docker/reports/reports.toml docker/reports/
RUN cargo build --release --locked -p mandrake-reports --bin mandrake-reports \
 && mkdir -p /out/reports /out/doc \
 && chmod 0700 /out/reports \
 && strip target/release/mandrake-reports \
 && install -m 0555 target/release/mandrake-reports /out/mandrake-reports \
 && install -m 0444 docker/reports/reports.toml /out/reports.toml \
 && install -m 0444 LICENSE-MIT LICENSE-APACHE /out/doc/

FROM gcr.io/distroless/cc-debian13:nonroot
ARG REVISION=unknown
LABEL org.opencontainers.image.title="mandrake-reports" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.revision="$REVISION"
COPY --from=build /out/mandrake-reports /usr/local/bin/mandrake-reports
COPY --from=build --chown=1001:1001 /out/reports /reports
COPY --from=build /out/reports.toml /etc/myth2/reports.toml
COPY --from=build /out/doc/ /usr/share/doc/mandrake-reports/
USER 1001:1001
EXPOSE 8082/tcp
ENTRYPOINT ["/usr/local/bin/mandrake-reports"]
CMD ["/etc/myth2/reports.toml"]
