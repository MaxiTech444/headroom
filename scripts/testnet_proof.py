#!/usr/bin/env python3
"""Check Headroom's offline registry finding against Stellar testnet.

    python3 scripts/testnet_proof.py [--source IDENTITY] [--network testnet]

Deploys contracts/fixtures/registry-instance to testnet, registers exactly
N* members (the boundary Headroom measured offline) using the same
deterministic addresses as the offline run, then:

  1. reads the contract instance entry from the network and compares its
     serialized size with Headroom's measurement at N*;
  2. submits the (N*+1)-th registration and records how the network rejects it.

Writes docs/testnet/registry-instance-overflow.json. Needs the Stellar CLI,
a funded identity, and `stellar contract build` in contracts/fixtures.
"""

import argparse
import base64
import hashlib
import json
import re
import struct
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WASM = ROOT / "contracts/fixtures/wasm/registry_instance.wasm"
CERT = ROOT / "evidence/registry-instance-overflow.cert.json"
OUT = ROOT / "docs/testnet/registry-instance-overflow.json"
BATCH = 250


def actor_bytes(seed: str, role: str, index: int) -> bytes:
    """Mirror of headroom_scenario::identity::actor_bytes for per-unit actors."""
    h = hashlib.sha256()
    for part in (b"actor", seed.encode(), role.encode(), struct.pack(">I", index)):
        h.update(struct.pack(">Q", len(part)))
        h.update(part)
    return h.digest()


def crc16_xmodem(data: bytes) -> int:
    crc = 0
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else (crc << 1)
            crc &= 0xFFFF
    return crc


def account_strkey(raw: bytes) -> str:
    payload = bytes([6 << 3]) + raw
    return base64.b32encode(payload + struct.pack("<H", crc16_xmodem(payload))).decode().rstrip("=")


def stellar(args, check=True):
    proc = subprocess.run(["stellar", *args], capture_output=True, text=True)
    if check and proc.returncode != 0:
        sys.exit(f"stellar {' '.join(args[:4])} ... failed:\n{proc.stderr.strip()}")
    return proc


def tx_hashes(text: str):
    return list(dict.fromkeys(re.findall(r"\b[0-9a-f]{64}\b", text)))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--source", default="headroom-proof")
    ap.add_argument("--network", default="testnet")
    a = ap.parse_args()
    net = ["--network", a.network]
    src = ["--source-account", a.source]

    cert = json.loads(CERT.read_text())
    n_star = cert["result"]["n_star"]
    scenario = cert["scenario"]["definition"]
    seed = scenario["population"]["seed"]
    wasm_sha = hashlib.sha256(WASM.read_bytes()).hexdigest()
    if wasm_sha != cert["contract"]["wasm_sha256"]:
        sys.exit(f"{WASM} is not the WASM the certificate measured ({wasm_sha} != {cert['contract']['wasm_sha256']})")
    offline = next(r for r in cert["rungs"] if r["n"] == n_star)
    offline_entry = offline["steps"][0]["largest_written_entry"]["entry_bytes"]
    print(f"certificate: N* = {n_star}, instance entry {offline_entry} B at N*")

    deploy = stellar(["contract", "deploy", "--wasm", str(WASM), *src, *net])
    contract = deploy.stdout.strip().splitlines()[-1]
    print(f"deployed {contract}")

    members = [account_strkey(actor_bytes(seed, "member", i)) for i in range(n_star + 1)]
    batches = []
    for start in range(0, n_star, BATCH):
        chunk = members[start : min(start + BATCH, n_star)]
        proc = stellar(["contract", "invoke", "--id", contract, *src, *net, "--", "register_many", "--new_members", json.dumps(chunk)])
        count = int(proc.stdout.strip())
        hashes = tx_hashes(proc.stderr)
        batches.append({"first_unit": start, "members": len(chunk), "count_after": count, "tx": hashes[-1] if hashes else None})
        print(f"  registered {start}..{start + len(chunk) - 1}: count = {count}")
    if batches[-1]["count_after"] != n_star:
        sys.exit(f"expected {n_star} members on chain, got {batches[-1]['count_after']}")

    entry = json.loads(stellar(["ledger", "entry", "fetch", "contract-data", "--contract", contract, "--instance", "--output", "xdr", *net]).stdout)
    record = entry["entries"][0]
    entry_xdr = base64.b64decode(record["xdr"])
    # The RPC returns LedgerEntryData; the network's size check covers the full
    # LedgerEntry, which adds lastModifiedLedgerSeq (4 B) and the entry ext (4 B).
    onchain_entry = len(entry_xdr) + 8
    print(f"on-chain instance entry: {onchain_entry} B (LedgerEntryData {len(entry_xdr)} B + 8 B framing); offline: {offline_entry} B")

    overflow = stellar(["contract", "invoke", "--id", contract, *src, *net, "--", "register", "--member", members[n_star]], check=False)
    overflow_text = (overflow.stdout + overflow.stderr).strip()
    rejected = overflow.returncode != 0
    signed = re.search(r"Signing transaction: ([0-9a-f]{64})", overflow_text)
    reported = re.search(r'size exceeds network config maximum size"\},\{"u64":"(\d+)"\},\{"u64":"(\d+)"', overflow_text)
    result_code = re.search(r"InvokeHostFunction\(\s*(\w+)", overflow_text)
    print(f"registration #{n_star + 1}: {'rejected' if rejected else 'ACCEPTED'}")

    explorer = "https://stellar.expert/explorer/testnet"
    receipt = {
        "claim": f"registry-instance holds {n_star} members; the {n_star + 1}-th registration is rejected",
        "network": a.network,
        "checked_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "contract": contract,
        "contract_link": f"https://lab.stellar.org/r/testnet/contract/{contract}",
        "wasm_sha256": wasm_sha,
        "certificate": str(CERT.relative_to(ROOT)),
        "certificate_measurement_hash": cert["measurement_hash"],
        "population": {"seed": seed, "role": "member", "units": n_star, "batches": [dict(b, link=f"{explorer}/tx/{b['tx']}" if b["tx"] else None) for b in batches]},
        "instance_entry": {
            "onchain_ledger_entry_bytes": onchain_entry,
            "onchain_ledger_entry_data_bytes": len(entry_xdr),
            "offline_entry_bytes_at_n_star": offline_entry,
            "match": onchain_entry == offline_entry,
            "last_modified_ledger": record.get("lastModifiedLedgerSeq"),
        },
        "overflow_attempt": {
            "unit": n_star,
            "member": members[n_star],
            "rejected": rejected,
            "tx": signed.group(1) if signed else None,
            "link": f"{explorer}/tx/{signed.group(1)}" if signed else None,
            "result_code": result_code.group(1) if result_code else None,
            "network_reported_entry_bytes": int(reported.group(1)) if reported else None,
            "network_reported_limit_bytes": int(reported.group(2)) if reported else None,
            "headroom_predicted_entry_bytes": next(
                (r["failure"]["exceeded"][0]["measured"] for r in cert["rungs"] if r["n"] == n_star + 1 and r.get("failure")), None
            ),
            "cli_output": overflow_text[-1500:],
        },
    }
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(receipt, indent=2) + "\n")
    print(f"wrote {OUT.relative_to(ROOT)}")
    attempt = receipt["overflow_attempt"]
    print(f"network reported {attempt['network_reported_entry_bytes']} > {attempt['network_reported_limit_bytes']}; Headroom predicted {attempt['headroom_predicted_entry_bytes']}")
    ok = receipt["instance_entry"]["match"] and rejected and attempt["network_reported_entry_bytes"] == attempt["headroom_predicted_entry_bytes"]
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
