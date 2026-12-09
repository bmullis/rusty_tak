"""Bounded follow-up to the observed unsupported-version retry timeout."""
import argparse
import json
from pathlib import Path
import time
import live

parser = argparse.ArgumentParser()
parser.add_argument("--root",type=Path,required=True)
parser.add_argument("--port",type=int,default=28089)
parser.add_argument("--hostname",default="rt26-a")
parser.add_argument("--output",type=Path,required=True)
args = parser.parse_args()
results = []
for delay in [0,1]:
    client = live.Client(args,"rt26-receiver")
    row = {"delay_seconds":delay,"announcement":client.announcement}
    try:
        row["unsupported"] = client.negotiate("99")
        time.sleep(delay)
        request = live.event("rt28a-retry-"+str(delay),"t-x-takp-q",'<TakControl><TakRequest version="1"/></TakControl>')
        row["retry_request"] = request
        client.socket.sendall(request.encode())
        try:
            row["response"] = client.until(lambda f:f.get("type")=="t-x-takp-r",3)
        except TimeoutError:
            row["response"] = None
            row["observation"] = "no response in 3 seconds"
    finally:
        client.socket.close()
    results.append(row)
args.output.write_text(json.dumps(results,indent=2)+"\n")
print(json.dumps([{ "delay":row["delay_seconds"],"response":row.get("response") is not None} for row in results]))
