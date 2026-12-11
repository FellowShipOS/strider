FROM debian:trixie
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends linux-image-amd64 nfs-kernel-server nfs-common rpcbind kmod iproute2 pkexec polkitd procps libxml2-utils >/dev/null && useradd -m -u 1000 chris && useradd -m -u 1001 sam
RUN rm -rf /usr/share/doc /usr/share/locale && mkdir -p /usr/libexec
