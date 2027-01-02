#!/usr/bin/env bash
# Run the Native and Hybrid PostgreSQL TLS fixtures using a fresh, isolated PostgreSQL instance.
set -euo pipefail
work=$(realpath "${1:?expected the qualification directory}")
proof_image=${2:?expected the compiler proof image}
database_image=${3:?expected the pinned database image}
runtime_image=${4:?expected the pinned Debian runtime image}
cluster="pyrustc-postgres-tls-${GITHUB_RUN_ID:-$$}"
certificates="$work/postgresql-tls-certs"
mkdir -p "$certificates"
trap 'docker stop "$cluster" >/dev/null 2>&1 || true' EXIT

docker run --rm --network none --volume "$certificates:/certs" --workdir /certs "$proof_image" sh -ec '
    umask 077
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=Python2LLVM-Fixture-CA \
        -keyout ca.key -out ca.pem
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=Untrusted-Fixture-CA \
        -keyout wrong.key -out wrong.pem
    openssl req -new -newkey rsa:2048 -nodes -subj /CN=localhost \
        -keyout server.key -out server.csr
    printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n" > server.ext
    openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial \
        -days 2 -extfile server.ext -out server.pem
    openssl verify -CAfile ca.pem server.pem
    rm -- ca.key wrong.key
'
docker run --rm -d --network none --name "$cluster" \
    -e POSTGRES_PASSWORD=v150-a2-fixture-password -e POSTGRES_INITDB_ARGS=--auth-host=scram-sha-256 \
    --volume "$certificates:/fixtures:ro" "$database_image" sh -ec '
        install -d -o postgres -g postgres -m 700 /tls
        install -o postgres -g postgres -m 600 /fixtures/server.key /tls/server.key
        install -o postgres -g postgres -m 644 /fixtures/server.pem /tls/server.pem
        exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tls/server.pem -c ssl_key_file=/tls/server.key
    '
ready=false
for attempt in {1..40}; do
    if docker exec "$cluster" pg_isready -h localhost -U postgres; then
        ready=true
        break
    fi
    sleep 0.25
done
test "$ready" = true

docker run --rm --network "container:$cluster" \
    --volume "$PWD:/source:ro" --volume "$work:/qualification" --workdir /source \
    -e PGPASSWORD=v150-a2-fixture-password -e PGSSLMODE=verify-full \
    -e PGSSLROOTCERT=/qualification/postgresql-tls-certs/ca.pem \
    -e PYRUSTC_POSTGRES_CA_FILE=/qualification/postgresql-tls-certs/ca.pem \
    -e P150_POSTGRES_REFERENCE='postgresql://postgres:v150-a2-fixture-password@localhost:5432/postgres?sslmode=require' \
    -e ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 -e UBSAN_OPTIONS=halt_on_error=1 \
    "$proof_image" sh -ec '
        fixtures=benchmarks/fixtures/fastapi
        python -m pip --disable-pip-version-check install --no-index --require-hashes -q \
            --find-links /qualification/wheels -r "$fixtures/requirements-linux-amd64.txt" \
            -r "$fixtures/requirements-postgresql.txt"
        bash /qualification/candidate/native/install.sh --prefix /qualification/pg-tls-native
        bash /qualification/candidate/hybrid/install.sh --prefix /qualification/pg-tls-hybrid
        python -B "$fixtures/check_v150_postgresql_tls.py" \
            --cli /qualification/pg-tls-native/bin/pyrustc --hybrid-cli /qualification/pg-tls-hybrid/bin/pyrustc \
            --compiler /qualification/postgresql-tools/compiler --upstream .ci-fixtures/postgresql \
            --wrong-ca /qualification/postgresql-tls-certs/wrong.pem \
            --output /qualification/postgresql-adoption-tls.elf --receipt /qualification/a2-postgresql-tls.json
    '

docker run --rm --network "container:$cluster" --volume "$work:/qualification:ro" \
    -e PGPASSWORD=v150-a2-fixture-password -e PYRUSTC_POSTGRES_CA_FILE=/qualification/postgresql-tls-certs/ca.pem \
    --volume "$PWD/benchmarks/fixtures/fastapi/check_service_deployment.sh:/check.sh:ro" \
    "$runtime_image" /bin/bash /check.sh /qualification --postgresql-adoption-tls
