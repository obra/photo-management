"""Decode the exact approved eight textual JPEG representations; no hash."""
import base64, json, os, stat, sys
from pathlib import Path

def decode(encoded,dest):
    rows=json.loads((encoded/'MANIFEST.json').read_text())
    if len(rows)!=8 or [r['file'] for r in rows]!=[f'{i:02}.jpg' for i in range(8)]:
        raise ValueError('exact eight slots required')
    for i,row in enumerate(rows):
        if set(row)!={'file','chunks','decoded_bytes'} or not 0<row['decoded_bytes']<=400000:
            raise ValueError('fixture manifest bound')
        chunks=row['chunks']
        if not 1<=len(chunks)<=17 or chunks!=[f'{i:02}-{j:02}.b64' for j in range(len(chunks))]:
            raise ValueError('exact sequential chunk names required')
        pieces=[]
        for name in chunks:
            p=encoded/name;s=p.lstat()
            if not stat.S_ISREG(s.st_mode) or not 0<s.st_size<=(540_001 if len(chunks)==1 else 32769):
                raise ValueError('text chunk bound')
            pieces.append(p.read_bytes().strip())
        raw=base64.b64decode(b''.join(pieces),validate=True)
        if len(raw)!=row['decoded_bytes']:
            raise ValueError('decoded byte length bound')
        fd=os.open(dest/row['file'],os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW|os.O_WRONLY,0o600)
        with os.fdopen(fd,'wb') as f:f.write(raw)
if __name__=='__main__':
    if len(sys.argv)!=3:raise SystemExit('decode_natural_photos.py ENCODED_DIR EXISTING_DEST_DIR')
    decode(*map(Path,sys.argv[1:]))
