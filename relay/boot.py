# Bootstrap for hosts that run a stock python image (e.g. Render "existing image" python:3.12-slim):
# installs deps, fetches app.py from the public Hugging Face repo, starts uvicorn on $PORT.
import os, subprocess, sys, urllib.request
BASE = os.environ.get("RELAY_SRC", "https://huggingface.co/scbedre/rust-blender-relay/resolve/main")
subprocess.check_call([sys.executable, "-m", "pip", "install", "-q", "--no-cache-dir", "fastapi==0.115.12", "uvicorn[standard]==0.34.2"])
os.makedirs("/tmp/relay", exist_ok=True)
urllib.request.urlretrieve(BASE + "/app.py", "/tmp/relay/app.py")
os.chdir("/tmp/relay")
port = os.environ.get("PORT", "10000")
os.execvp(sys.executable, [sys.executable, "-m", "uvicorn", "app:app", "--host", "0.0.0.0", "--port", port, "--proxy-headers",
          "--forwarded-allow-ips", "*", "--ws-ping-interval", "20", "--ws-ping-timeout", "30", "--ws-max-size", "33554432", "--timeout-keep-alive", "75"])
