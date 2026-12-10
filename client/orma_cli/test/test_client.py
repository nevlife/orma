import socket
import subprocess

import orma_client
import pytest
from conftest import ORMA, Fake, wait_for

RELAY = ORMA / "target/release/orma-relay"


@pytest.mark.parametrize(
    "address, expected",
    [
        ("orin", ("orin", 7470)),
        ("orin:7471", ("orin", 7471)),
        ("192.168.0.3:9", ("192.168.0.3", 9)),
        ("[fe80::1]:7471", ("fe80::1", 7471)),
        ("[fe80::1]", ("fe80::1", 7470)),
        ("fe80::1", ("fe80::1", 7470)),
    ],
)
def test_parse_address(address, expected):
    assert orma_client.parse_address(address) == expected


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_connect_through_relay(runtime):
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "-p", "orma-relay"], cwd=ORMA, check=True
    )
    fake = Fake(runtime / "orma" / "collectd.sock", runtime / "requests.log")
    port = free_port()
    relay = subprocess.Popen([RELAY, "--no-mdns", "--port", str(port)])
    try:

        def listening():
            with socket.socket() as s:
                return s.connect_ex(("127.0.0.1", port)) == 0

        wait_for(listening)
        client = orma_client.connect("test", address=f"127.0.0.1:{port}")
        assert client.state is not None
        client.close()
        wait_for(lambda: any(r["op"] == "bye" for r in fake.requests()))
        assert [r["op"] for r in fake.requests()][:1] == ["hello"]
    finally:
        relay.kill()
        relay.wait()
        fake.stop()


def test_connect_to_nothing_names_the_address():
    with pytest.raises(orma_client.OrmaError, match="orma-relay at 127.0.0.1:1"):
        orma_client.connect("test", address="127.0.0.1:1")
