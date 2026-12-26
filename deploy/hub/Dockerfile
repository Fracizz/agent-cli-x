FROM rust:1.93-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY skills/agent-cli-x/SKILL.md skills/agent-cli-x/
COPY src src
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /src/target/release/agent-cli-x /usr/local/bin/agent-cli-x
RUN install -d -m 0700 -o 65532 -g 65532 /data
ENV AGENT_CLI_X_HOME=/data AGENT_CLI_X_NO_UPDATE_CHECK=1
USER 65532:65532
EXPOSE 47822
ENTRYPOINT ["agent-cli-x", "hub"]
CMD ["serve"]
