"""Bounded acquisition of exact previously verified Commons display URLs. No source bytes leave runner."""
import json,sys,time,urllib.request,urllib.parse,urllib.error,io,os,math
from pathlib import Path
from PIL import Image,ImageOps, __version__ as pillow_version
from collections import Counter
MAN=Path(__file__).with_name('panel.json')
ALLOWED={'CC BY-SA 4.0','CC BY-SA 3.0','CC BY-SA 2.0','CC BY 4.0','CC BY 2.0','FAL','Public domain','CC0'}
HOSTS={'thumb.wikimedia.org','upload.wikimedia.org'}
LIMIT=8*1024*1024
def validate(rows):
    expected=Counter({('macro','award_positive'):6,('landscape','award_positive'):6,('architecture','award_positive'):6,('macro','ordinary_entry'):12,('landscape','ordinary_entry'):11,('architecture','ordinary_entry'):9})
    if len(rows)!=50 or Counter((r['category'],r['label']) for r in rows)!=expected:raise ValueError('panel_size')
    if [r['id'] for r in rows]!=list(range(1,51)) or len({r['key'] for r in rows})!=50 or len({r['filePage'] for r in rows})!=50:raise ValueError('panel_ids')
    for genre in ('macro','landscape','architecture'):
        subset=[r for r in rows if r['category']==genre]
        if any(len({r[k].strip().casefold() for r in subset})!=len(subset) for k in ('author','uploader')):raise ValueError('creator_duplicate')
    for r in rows:
        if r['year']!=2023 or r['license'] not in ALLOWED or r.get('restrictions') or not r['author'] or not r['filePage'] or not r['awardPage']:raise ValueError('rights')
        if r['label']=='ordinary_entry' and not r.get('entryCategory'):raise ValueError('entry_source')
        u=urllib.parse.urlsplit(r['sourceUrl'])
        if u.scheme!='https' or u.hostname not in HOSTS or u.username or u.password or u.port or not u.path.startswith('/wikipedia/commons/'):raise ValueError('source')
        if not all(type(n) is int and 0<n<=800 for n in r['analysisDimensions']):raise ValueError('dims')
        if not all(type(n) is int and 0<n<=2100 for n in r['downloadedDimensions']):raise ValueError('dims')
        if not isinstance(r['nimaScore'],(int,float)) or not math.isfinite(r['nimaScore']) or not 1<=r['nimaScore']<=10:raise ValueError('nima')
    return rows
class RestrictRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,req,fp,code,msg,headers,newurl):
        u=urllib.parse.urlsplit(newurl)
        if u.scheme!='https' or u.hostname not in HOSTS or u.username or u.password or u.port or not u.path.startswith('/wikipedia/commons/'):raise ValueError('redirect')
        return super().redirect_request(req,fp,code,msg,headers,newurl)
def download(url):
    opener=urllib.request.build_opener(RestrictRedirect())
    for attempt in range(2):
        req=urllib.request.Request(url,headers={'User-Agent':'Teststrip-Award-Aesthetic-Research/0.1 (https://github.com/obra/photo-management)'})
        try:
            with opener.open(req,timeout=18) as resp:
                if resp.headers.get_content_type()!='image/jpeg':raise ValueError('not_jpeg')
                if int(resp.headers.get('Content-Length','0'))>LIMIT:raise ValueError('size')
                data=resp.read(LIMIT+1)
                if len(data)>LIMIT:raise ValueError('size')
                return data
        except urllib.error.HTTPError as e:
            if e.code not in (429,502,503,504) or attempt: raise
            retry=e.headers.get('Retry-After','')
            if retry.isdigit() and int(retry)>60: raise ValueError('long_retry')
            time.sleep(max(12,int(retry) if retry.isdigit() else 12))
        except (urllib.error.URLError,TimeoutError):
            if attempt:raise
            time.sleep(12)
def transform(data,row):
    Image.MAX_IMAGE_PIXELS=5_000_000
    with Image.open(io.BytesIO(data)) as source:
        if source.format!='JPEG' or max(source.size)>2100 or min(source.size)<1:raise ValueError('size')
        im=ImageOps.exif_transpose(source).convert('RGB')
        if list(im.size)!=row['downloadedDimensions']:raise ValueError('display_dimensions')
        im.thumbnail((800,800),Image.Resampling.LANCZOS)
        if list(im.size)!=row['analysisDimensions']:raise ValueError('analysis_dimensions')
        out=io.BytesIO(); im.save(out,format='JPEG',quality=94,subsampling=0)
    return out.getvalue()
def main():
    if pillow_version!='13.0.0':raise ValueError('pillow_version')
    rows=validate(json.loads(MAN.read_text()))
    root=Path(sys.argv[1]); root.mkdir(mode=0o700,parents=False,exist_ok=False)
    start=time.monotonic(); available=[]
    for row in rows:
        if time.monotonic()-start>240:break
        try:
            out=transform(download(row['sourceUrl']),row)
            f=root/f"{row['id']:03}.jpg";f.write_bytes(out);f.chmod(0o400)
            available.append(row['id'])
        except Exception: pass # suppress source identity/URL and raw errors
        time.sleep(2)
    (root/'available.json').write_text(json.dumps(available))
    print(json.dumps({'planned':len(rows),'acquired':len(available)}))
if __name__=='__main__':main()
