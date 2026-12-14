"""Retrieve only the pinned public TLS certificate. No installer is executed."""
from pathlib import Path
import urllib.request, hashlib
target = Path(__file__).resolve().parent/'assets/auth-certificate.pem'
if target.is_file():
    data = target.read_bytes()
else:
    request = urllib.request.Request('https://glg-studio.com/liwo-updates/LiWo-Rust-1.4.64.exe', headers={'Range':'bytes=21036058-21037583'})
    with urllib.request.urlopen(request, timeout=35) as response:
        if response.status != 206: raise ValueError('Expected byte range')
        data = response.read(1527)
if hashlib.sha256(data).hexdigest() != '20b997bd2290a23aa5b3bd9663c8d2dbb20aff1ee04c81661ac905c3e2c84d2f': raise ValueError('Unexpected public certificate')
if not target.exists():
    with target.open('xb') as f: f.write(data)
print('Public certificate SHA-256 OK')
