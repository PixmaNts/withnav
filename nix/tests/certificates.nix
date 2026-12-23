# An authority of the tests' own and a certificate for every name under example.test.
{ pkgs }:
pkgs.runCommand "test-certificates" { nativeBuildInputs = [ pkgs.openssl ]; } ''
  mkdir $out
  cd $out
  key() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:prime256v1 -out "$1"; }
  key ca.key
  openssl req -x509 -new -key ca.key -days 36500 -subj "/CN=Test authority" \
    -addext "keyUsage=critical,keyCertSign,cRLSign" -out ca.pem
  key server.key
  openssl req -new -key server.key -subj "/CN=example.test" |
    openssl x509 -req -CA ca.pem -CAkey ca.key -days 36500 -out server.pem \
      -extfile <(echo "subjectAltName=DNS:*.example.test")
''
