FROM rust:1.100.0-trixie AS dev

ARG UID=1000
ARG GID=1000

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      clang \
      pkg-config \
      libwayland-dev \
      libxkbcommon-dev \
      libfontconfig-dev \
      libfreetype-dev \
      libvulkan1 \
      mesa-vulkan-drivers \
      libegl1 \
      libgl1-mesa-dri \
      fonts-dejavu-core \
      fonts-jetbrains-mono \
      fonts-noto-color-emoji \
      fonts-noto-core \
      docker-cli \
      netcat-openbsd \
      openssh-client \
      openssh-server \
      openssl \
      postgresql-common \
      jq \
      python3 \
      shellcheck \
      linux-perf \
      libc6-dbg \
 && sed -i 's/^#\?create_main_cluster.*/create_main_cluster = false/' /etc/postgresql-common/createcluster.conf \
 && apt-get install -y --no-install-recommends postgresql mariadb-server mariadb-client \
 && rm -rf /var/lib/apt/lists/* /var/lib/mysql/* \
 && rm -f /etc/ssh/ssh_host_*_key /etc/ssh/ssh_host_*_key.pub \
 && install -d -m 755 /run/sshd

RUN rustup component add clippy rustfmt rust-analyzer rust-src llvm-tools

RUN curl -fsSL "https://github.com/cargo-bins/cargo-binstall/releases/download/v1.26.1/cargo-binstall-$(uname -m)-unknown-linux-musl.tgz" \
      | tar -xz -C /usr/local/cargo/bin \
 && cargo binstall --no-confirm --locked cargo-nextest@0.9.150 cargo-deny@0.20.2 cargo-insta@1.49.0 cargo-mutants@27.1.0 inferno@0.12.8 rustfilt@0.2.1 cargo-llvm-cov@0.9.4 \
 && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

RUN groupadd -g "$GID" dev \
 && useradd -m -u "$UID" -g "$GID" -s /bin/bash dev \
 && install -d -o dev -g dev /usr/local/cargo/registry /usr/local/cargo/git /home/dev/target /workspace \
 && install -d -o dev -g dev /home/dev/.config /home/dev/.local /home/dev/.local/state \
 && install -d -o dev -g dev -m 700 "/run/user/$UID"

USER dev
ENV CARGO_TARGET_DIR=/home/dev/target \
    XDG_RUNTIME_DIR=/run/user/$UID \
    LANG=C.UTF-8
WORKDIR /workspace
CMD ["bash"]

FROM dev AS gui

USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      mesa-utils \
      vulkan-tools \
      wayland-utils \
      wl-clipboard \
 && rm -rf /var/lib/apt/lists/*
USER dev
