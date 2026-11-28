FROM alpine:3.22

RUN apk add --no-cache openssh-server && adduser -D porthole && passwd -d porthole

CMD ["sh", "-ec", "ssh-keygen -A; mkdir -p /home/porthole/.ssh; cat /fixture/*.pub > /home/porthole/.ssh/authorized_keys; chown -R porthole:porthole /home/porthole/.ssh; chmod 700 /home/porthole/.ssh; chmod 600 /home/porthole/.ssh/authorized_keys; exec /usr/sbin/sshd -De -o HostKey=/etc/ssh/ssh_host_ed25519_key -o AllowUsers=porthole -o PasswordAuthentication=no -o KbdInteractiveAuthentication=no -o AllowTcpForwarding=local -o PermitTTY=no -o ForceCommand=/bin/false"]
