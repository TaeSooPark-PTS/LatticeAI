#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -eq 0 ] || [ "$(id -u)" -ne 0 ]; then
  echo "usage, as root: scripts/with_mail_and_mqtt.sh <command> [arguments]" >&2
  echo "Runs a command beside a mail server and an MQTT broker that only this computer reaches." >&2
  exit 2
fi
for program in dovecot postfix mosquitto mosquitto_passwd openssl; do
  command -v "$program" >/dev/null || { echo "$program is not installed" >&2; exit 2; }
done

place=$(mktemp -d /tmp/lattice-servers.XXXXXX)
chmod 755 "$place"
name=$(hostname)
secret=$(openssl rand -hex 16)
broker=
mail=
post=

finish() {
  status=$?
  [ -z "$post" ] || postfix -c "$place/post" stop >/dev/null 2>&1 || true
  [ -z "$mail" ] || doveadm -c "$place/dovecot.conf" stop >/dev/null 2>&1 || true
  [ -z "$broker" ] || { kill "$broker" && wait "$broker"; } 2>/dev/null || true
  if [ "$status" -ne 0 ]; then
    tail -n 30 "$place"/*.log >&2 || true
  fi
  case "$place" in /tmp/lattice-servers.*) rm -rf -- "$place" ;; esac
  exit "$status"
}
trap finish EXIT

mkdir "$place/tls" "$place/mail" "$place/run" "$place/state" "$place/post" "$place/queue" "$place/post-data"
chown mail:mail "$place/mail"
chown postfix "$place/post-data"

openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Lattice test authority" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign" \
  -keyout "$place/tls/authority.key" -out "$place/tls/authority.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=$name" \
  -keyout "$place/tls/server.key" -out "$place/tls/server.csr" 2>/dev/null
printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' "$name" >"$place/tls/server.ext"
openssl x509 -req -days 2 -in "$place/tls/server.csr" -extfile "$place/tls/server.ext" \
  -CA "$place/tls/authority.pem" -CAkey "$place/tls/authority.key" -CAcreateserial \
  -out "$place/tls/server.pem" 2>/dev/null

for person in alice bob; do
  printf '%s@mail.test:{PLAIN}%s\n' "$person" "$secret"
done >"$place/people"
chown root:dovecot "$place/people"
chmod 640 "$place/people"

cat >"$place/dovecot.conf" <<CONF
base_dir = $place/run
state_dir = $place/state
log_path = $place/dovecot.log
listen = 127.0.0.1
protocols = imap lmtp
ssl = yes
ssl_cert = <$place/tls/server.pem
ssl_key = <$place/tls/server.key
first_valid_uid = 1
mail_location = maildir:$place/mail/%u
passdb {
  driver = passwd-file
  args = $place/people
}
userdb {
  driver = static
  args = uid=mail gid=mail home=$place/mail/%u
}
namespace inbox {
  inbox = yes
  mailbox Trash {
    auto = create
    special_use = \Trash
  }
}
service imap-login {
  inet_listener imap {
    port = 143
  }
  inet_listener imaps {
    port = 993
  }
}
service lmtp {
  unix_listener deliver {
    mode = 0600
    user = postfix
  }
}
service auth {
  unix_listener sign-in {
    mode = 0600
    user = postfix
  }
}
CONF

cat >"$place/post/main.cf" <<CONF
compatibility_level = 3.6
queue_directory = $place/queue
data_directory = $place/post-data
command_directory = $(postconf -h command_directory)
daemon_directory = $(postconf -h daemon_directory)
maillog_file_prefixes = $place
maillog_file = $place/postfix.log
inet_interfaces = 127.0.0.1
inet_protocols = ipv4
myhostname = mail.test
mydestination =
relay_domains =
virtual_mailbox_domains = mail.test
virtual_mailbox_maps = inline:{ { alice@mail.test = yes }, { bob@mail.test = yes } }
virtual_transport = lmtp:unix:$place/run/deliver
default_transport = error:5.7.1 nothing leaves this test server
relay_transport = error:5.7.1 nothing leaves this test server
smtpd_relay_restrictions = reject_unauth_destination
smtpd_recipient_restrictions = reject_unauth_destination, permit_sasl_authenticated, reject
smtpd_sasl_auth_enable = yes
smtpd_sasl_type = dovecot
smtpd_sasl_path = $place/run/sign-in
smtpd_tls_security_level = may
smtpd_tls_cert_file = $place/tls/server.pem
smtpd_tls_key_file = $place/tls/server.key
CONF
cat >"$place/post/master.cf" <<CONF
127.0.0.1:587 inet n - n - - smtpd
127.0.0.1:465 inet n - n - - smtpd -o smtpd_tls_wrappermode=yes
pickup unix n - n 60 1 pickup
cleanup unix n - n - 0 cleanup
qmgr unix n - n 300 1 qmgr
tlsmgr unix - - n 1000? 1 tlsmgr
rewrite unix - - n - - trivial-rewrite
bounce unix - - n - 0 bounce
defer unix - - n - 0 bounce
trace unix - - n - 0 bounce
proxymap unix - - n - - proxymap
error unix - - n - - error
retry unix - - n - - error
lmtp unix - - n - - lmtp
anvil unix - - n - 1 anvil
postlog unix-dgram n - n - 1 postlogd
CONF

touch "$place/broker.people"
chmod 600 "$place/broker.people"
mosquitto_passwd -b "$place/broker.people" lattice "$secret"
cat >"$place/broker.conf" <<CONF
user root
allow_anonymous false
password_file $place/broker.people
log_type error
log_type warning
log_type subscribe
listener 1883 127.0.0.1
listener 8883 127.0.0.1
certfile $place/tls/server.pem
keyfile $place/tls/server.key
CONF

dovecot -c "$place/dovecot.conf"
mail=1
postfix -c "$place/post" start >/dev/null 2>&1
post=1
mosquitto -c "$place/broker.conf" >"$place/broker.log" 2>&1 &
broker=$!

for port in 143 993 587 465 1883 8883; do
  for _ in $(seq 100); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then continue 2; fi
    sleep 0.1
  done
  echo "nothing listens on port $port" >&2
  exit 1
done

export LATTICE_TEST_BROKER_LOG="$place/broker.log"
export LATTICE_TEST_SERVERS="$name" LATTICE_TEST_SECRET="$secret" SSL_CERT_FILE="$place/tls/authority.pem"
"$@"
