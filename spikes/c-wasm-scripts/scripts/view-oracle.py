"""Prints one line per oracle result: id, then output JSON or the error message."""
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
for r in d["results"]:
    v = r["outputJson"] if r["success"] else "ERR " + repr(r["errorMessage"])
    line = r["id"][:44].ljust(44) + " " + (v or "")[:170].replace("\n", "\\n")
    print(line.encode("utf-8", "backslashreplace").decode("utf-8"))
