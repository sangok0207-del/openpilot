"""sangok CI: publish interesting build-log lines as one public annotation
(job logs need a GitHub login; annotations do not)."""
import os
import re
import sys

path = sys.argv[1]
lines = open(path, errors="replace").read().splitlines() if os.path.exists(path) else ["no build.log"]
keep = [l for l in lines if re.search(r"error|Error|failed|^\[|Finished|sangok-|ELF|rustc ", l)][-60:]
print("::notice title=build log::" + "%0A".join(l.replace("%", "%25").replace("\r", "") for l in keep))
