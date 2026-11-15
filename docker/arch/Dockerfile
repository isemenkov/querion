FROM archlinux:base-devel-20261108.0.623074

ARG UID=1000
ARG GID=1000

RUN pacman -Syu --noconfirm --needed cargo clang git namcap desktop-file-utils \
 && pacman -Scc --noconfirm

RUN groupadd -g "$GID" builder \
 && useradd -m -u "$UID" -g "$GID" -s /bin/bash builder \
 && echo 'builder ALL=(root) NOPASSWD: /usr/bin/pacman' > /etc/sudoers.d/builder \
 && chmod 0440 /etc/sudoers.d/builder \
 && install -d -o builder -g builder /home/builder/.cargo /workspace

USER builder
ENV LANG=C.UTF-8
WORKDIR /workspace
CMD ["bash"]
