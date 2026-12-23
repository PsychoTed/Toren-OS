#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Makes the certificates for the tests, valid from 2026 to 2126. The keys protect nothing.
set -eu
cd "$(dirname "$0")"
FROM=20260101000000Z
TO=21260101000000Z
work=$(mktemp -d)

# key <name> <openssl genpkey options>
key() {
    name=$1
    shift
    openssl genpkey -quiet "$@" -outform DER -out "$name.key"
}

# authority <name> <digest>
authority() {
    printf '%s\n' '[ca]' 'default_ca=d' '[d]' "database=$work/$1" "new_certs_dir=$work" \
        'policy=p' 'rand_serial=yes' 'default_md=sha256' '[p]' 'commonName=supplied' \
        '[req]' 'distinguished_name=n' '[n]' > "$work/$1.conf"
    : > "$work/$1"
    printf '%s\n' 'basicConstraints=critical,CA:true' 'keyUsage=critical,keyCertSign' > "$work/ca"
    openssl req -new -config "$work/$1.conf" -key "$1.key" -keyform DER -subj "/CN=Test $1" -out "$work/$1.csr"
    openssl ca -batch -notext -config "$work/$1.conf" -selfsign -keyfile "$1.key" -keyform DER \
        -in "$work/$1.csr" -md "$2" -startdate $FROM -enddate $TO -extfile "$work/ca" -out "$work/$1.pem"
    openssl x509 -in "$work/$1.pem" -outform DER -out "$1.der"
}

# server <name> <authority> <digest>
server() {
    printf '%s\n' 'basicConstraints=CA:false' 'subjectAltName=DNS:server.test,IP:192.0.2.7,IP:10.0.2.100' > "$work/end"
    openssl req -new -config "$work/$2.conf" -key "$1.key" -keyform DER -subj "/CN=$1" -out "$work/$1.csr"
    openssl ca -batch -notext -config "$work/$2.conf" -cert "$work/$2.pem" -keyfile "$2.key" -keyform DER \
        -in "$work/$1.csr" -md "$3" -startdate $FROM -enddate $TO -extfile "$work/end" -out "$work/$1.pem"
    openssl x509 -in "$work/$1.pem" -outform DER -out "$1.der"
}

P256="-algorithm EC -pkeyopt ec_paramgen_curve:P-256"
P384="-algorithm EC -pkeyopt ec_paramgen_curve:P-384"
RSA="-algorithm RSA -pkeyopt rsa_keygen_bits"
# shellcheck disable=SC2086
{
    key authority-p384 $P384
    key authority-rsa $RSA:4096
    key p256 $P256
    key p384 $P384
    key rsa $RSA:2048
}
authority authority-p384 sha384
authority authority-rsa sha256
server p256 authority-p384 sha384
server p384 authority-rsa sha512
server rsa authority-rsa sha256

# What `src/signatures.rs` gets: a key in PKCS#1 and its signature of `message`. 1024 bits are too few.
for bits in 1024 2048; do
    # shellcheck disable=SC2086
    key "rsa-$bits" $RSA:$bits
    openssl rsa -inform DER -in "rsa-$bits.key" -RSAPublicKey_out -outform DER -out "rsa-$bits.public"
    printf message | openssl dgst -sha256 -keyform DER -sign "rsa-$bits.key" -out "rsa-$bits.signature"
    rm "rsa-$bits.key"
done
rm -r "$work" authority-*.key
