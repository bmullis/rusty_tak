# Reproduction of the PyTAK sender used for RT-06; credentials stay outside Git.
import asyncio
import configparser
from datetime import datetime, timedelta, timezone
from pathlib import Path
import sys
import os
from importlib.metadata import version
import xml.etree.ElementTree as ET
import pytak

async def main():
    seq = int(sys.argv[1])
    assert seq in (1, 2)
    assert version('pytak') == '7.6.1'
    root = Path(os.environ['RT06_CA_DIR'])
    config = configparser.ConfigParser(interpolation=None)
    config['sender'] = {
        'COT_URL': 'tls://localhost:26089',
        'PYTAK_TLS_CLIENT_CAFILE': str(root/'ca.pem'),
        'PYTAK_TLS_CLIENT_CERT': str(root/'certs/rustytak-sender/rustytak-sender.pem'),
        'PYTAK_TLS_CLIENT_KEY': str(root/'certs/rustytak-sender/rustytak-sender.nopass.key'),
        'PYTAK_TLS_DONT_VERIFY': '0', 'PYTAK_TLS_DONT_CHECK_HOSTNAME': '0',
        'PYTAK_TLS_SERVER_EXPECTED_HOSTNAME': 'localhost',
    }
    now = datetime.now(timezone.utc)
    stamp = lambda v: v.isoformat(timespec='milliseconds').replace('+00:00','Z')
    e = ET.Element('event', {'version':'2.0','uid':'rustytak-rt06-001','type':'a-f-G-U-C','how':'m-g','time':stamp(now),'start':stamp(now),'stale':stamp(now+timedelta(minutes=15))})
    ET.SubElement(e,'point',{'lat':'35.0000' if seq==1 else '35.0100','lon':'-110.0000' if seq==1 else '-110.0200','hae':'0','ce':'9999999','le':'9999999'})
    d = ET.SubElement(e,'detail')
    ET.SubElement(d,'contact',{'callsign':'RT06-001'})
    ET.SubElement(d,'remarks').text=f'Synthetic RT06 update {seq}'
    payload = ET.tostring(e)+b'\n'
    for attempt in range(int(sys.argv[2]) if len(sys.argv) > 2 else 1):
        _, writer = await pytak.protocol_factory(config['sender'])
        writer.write(payload)
        await writer.drain()
        writer.close()
        await writer.wait_closed()
        await asyncio.sleep(1)
    Path(f'/tmp/rt-06-event-{seq}.xml').write_bytes(payload)
    print(payload.decode())

asyncio.run(main())
