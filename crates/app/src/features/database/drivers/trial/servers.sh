#!/bin/sh
# The servers of the trials: containers of their own (`gs-trial-*`), of the
# official images, on free ports of this machine only, with made-up data.
#
#   servers.sh up postgres|postgres-tls|mysql|mariadb|mongo   starts and fills one
#   servers.sh up mysql-tls|mongo-tls     with the certificate of postgres-tls
#   servers.sh env                                            what the tests read
#   servers.sh stop                                           stops them all
#
# Then: eval "$(servers.sh env)"; cargo test … trial -- --ignored --test-threads 1
set -eu
here=$(cd "$(dirname "$0")" && pwd)
# Not secret: they only open these containers.
admin='Tr1al:adm@n/Ñ'
reader='Tr1al:re@der/Ñ'

wait_for() {
    tries=0
    until "$@" >/dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 120 ] || { echo "it doesn't start" >&2; exit 1; }
        sleep 1
    done
}

# Its data stays in the container: an empty `tmpfs` where the image would make
# a volume, and the data in another folder.
up() {
    name="gs-trial-$1"
    if docker container inspect "$name" >/dev/null 2>&1; then
        docker start "$name" >/dev/null
        return 1
    fi
}

port() {
    docker port "gs-trial-$1" "$2/tcp" 2>/dev/null | head -1
}

postgres() {
    sql() { docker exec -i "gs-trial-$1" psql -h 127.0.0.1 -qv ON_ERROR_STOP=1 -U admin trial; }
    up "$1" || { wait_for docker exec "gs-trial-$1" pg_isready -h 127.0.0.1 -U admin -d trial; return 0; }
    docker run -d --name "gs-trial-$1" --memory 700m -p 127.0.0.1::5432 \
        --tmpfs /var/lib/postgresql/data -e PGDATA=/gs/data \
        -e POSTGRES_USER=admin -e POSTGRES_PASSWORD="$admin" -e POSTGRES_DB=trial \
        postgres:17 -c max_locks_per_transaction=512 -c shared_buffers=64MB >/dev/null
    wait_for docker exec "gs-trial-$1" pg_isready -h 127.0.0.1 -U admin -d trial
    if [ "$1" = postgres ]; then
        sql "$1" <"$here/shop.postgres.sql"
        return
    fi
    # An authority of its own, and a certificate for `localhost` made by it.
    docker exec -u postgres -w /gs/data "gs-trial-$1" sh -euc '
        openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Trial authority" \
            -keyout ca.key -out ca.crt -addext "basicConstraints=critical,CA:TRUE"
        openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout server.key -out server.csr
        printf "subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n" >server.ext
        openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 3650 \
            -extfile server.ext -out server.crt
        chmod 600 server.key
        sed -i "s/^host /hostssl /" pg_hba.conf' 2>/dev/null
    echo "ALTER SYSTEM SET ssl = on; SELECT pg_reload_conf(); CREATE TABLE t AS SELECT 1 AS a;" | sql "$1" >/dev/null
}

mysql() {
    sql() { docker exec -i -e MYSQL_PWD="$admin" "gs-trial-$1" "$2" -h127.0.0.1 -uroot --default-character-set=utf8mb4; }
    client=mysql
    image=mysql:8.4
    [ "$1" = mysql ] || { client=mariadb; image=mariadb:11.4; }
    ready() { echo 'SELECT 1' | sql "$1" "$client"; }
    up "$1" || { wait_for ready "$1"; return 0; }
    docker run -d --name "gs-trial-$1" --memory 700m -p 127.0.0.1::3306 --tmpfs /var/lib/mysql \
        -e MYSQL_ROOT_PASSWORD="$admin" "$image" --datadir=/gs/data --innodb-buffer-pool-size=128M \
        --secure-file-priv=/tmp --event-scheduler=ON >/dev/null
    wait_for ready "$1"
    sql "$1" "$client" <"$here/shop.mysql.sql"
}

mongo() {
    shell() {
        docker exec -i gs-trial-mongo mongosh --quiet --host 127.0.0.1 -u admin -p "$admin" \
            --authenticationDatabase admin "$@"
    }
    ready() { shell --eval 'db.version()' </dev/null; }
    up mongo || { wait_for ready; return 0; }
    docker run -d --name gs-trial-mongo --memory 700m -p 127.0.0.1::27017 \
        --tmpfs /data/db --tmpfs /data/configdb \
        -e MONGO_INITDB_ROOT_USERNAME=admin -e MONGO_INITDB_ROOT_PASSWORD="$admin" \
        --entrypoint sh mongo:8 -c 'mkdir -p /gs/data && chown mongodb /gs/data && exec docker-entrypoint.sh mongod --dbpath /gs/data --wiredTigerCacheSizeGB 0.25' >/dev/null
    wait_for ready
    # The first server is of its setting up: the second is the good one.
    sleep 5
    wait_for ready
    shell trial <"$here/shop.mongo.js" >/dev/null
}

# With nothing in them: only to see who they are. The certificate is the one
# that `postgres-tls` made for itself, which has to have been started once.
secure() {
    up "$1" || return 0
    own=$(mktemp -d)
    for one in server.crt server.key ca.crt; do
        docker cp -q "gs-trial-postgres-tls:/gs/data/$one" "$own/$one"
    done
    cat "$own/server.crt" "$own/server.key" >"$own/both.pem"
    chmod 755 "$own"
    chmod 644 "$own"/*
    if [ "$1" = mysql-tls ]; then
        docker create --name "gs-trial-$1" --memory 700m -p 127.0.0.1::3306 --tmpfs /var/lib/mysql \
            -e MYSQL_ROOT_PASSWORD="$admin" -e MYSQL_USER=admin -e MYSQL_PASSWORD="$admin" -e MYSQL_DATABASE=trial \
            mysql:8.4 --datadir=/gs/data --innodb-buffer-pool-size=64M \
            --ssl-cert=/tls/server.crt --ssl-key=/tls/server.key --require-secure-transport=ON >/dev/null
    else
        docker create --name "gs-trial-$1" --memory 700m -p 127.0.0.1::27017 \
            --tmpfs /data/db --tmpfs /data/configdb --entrypoint sh mongo:8 \
            -c 'mkdir -p /gs/data && exec mongod --bind_ip_all --dbpath /gs/data --wiredTigerCacheSizeGB 0.25 \
                --tlsMode requireTLS --tlsCertificateKeyFile /tls/both.pem \
                --tlsCAFile /tls/ca.crt --tlsAllowConnectionsWithoutCertificates' >/dev/null
    fi
    docker cp -q "$own" "gs-trial-$1:/tls"
    docker start "gs-trial-$1" >/dev/null
    sleep 20
}

case "${1-}" in
up)
    case "$2" in
    postgres | postgres-tls) postgres "$2" ;;
    mysql | mariadb) mysql "$2" ;;
    mongo) mongo ;;
    mysql-tls | mongo-tls) secure "$2" ;;
    *) exit 2 ;;
    esac
    ;;
env)
    echo "export GS_TRIAL_ADMIN='$admin' GS_TRIAL_READER='$reader'"
    for one in postgres:5432 postgres-tls:5432 mysql:3306 mariadb:3306 mongo:27017 mysql-tls:3306 mongo-tls:27017; do
        name=${one%:*}
        at=$(port "$name" "${one#*:}")
        [ -z "$at" ] || echo "export GS_TRIAL_$(echo "$name" | tr 'a-z-' 'A-Z_')=$at"
    done
    if docker cp -q gs-trial-postgres-tls:/gs/data/ca.crt "${TMPDIR:-/tmp}/gs-trial-ca.crt" 2>/dev/null; then
        echo "export GS_TRIAL_AUTHORITY='${TMPDIR:-/tmp}/gs-trial-ca.crt'"
    fi
    ;;
stop)
    for one in $(docker ps --filter name=^gs-trial- --format '{{.Names}}'); do
        docker stop "$one"
    done
    ;;
*)
    sed -n '2,13p' "$0"
    exit 2
    ;;
esac
