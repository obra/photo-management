"""Bounded acquisition of exact previously verified Commons display URLs. No source bytes leave runner."""
import json,sys,time,urllib.request,urllib.parse,urllib.error,io,os,math
from pathlib import Path
from PIL import Image,ImageOps, UnidentifiedImageError, __version__ as pillow_version
from collections import Counter
MAN=Path(__file__).with_name('panel.json')
ALLOWED={'CC BY-SA 4.0','CC BY-SA 3.0','CC BY-SA 2.0','CC BY 4.0','CC BY 2.0','FAL','Public domain','CC0'}
HOSTS={'thumb.wikimedia.org','upload.wikimedia.org'}
LIMIT=8*1024*1024
def validate(rows):
    import unicodedata
    def creator(s):return ''.join(c for c in unicodedata.normalize('NFKC',s).casefold() if c.isalnum())
    expected=Counter({(2022,'winner'):10,(2022,'finalist'):10,(2023,'winner'):8,(2023,'finalist'):8,(2024,'winner'):6,(2024,'finalist'):6})
    if len(rows)!=48 or Counter((r['year'],r['label']) for r in rows)!=expected:raise ValueError('panel_size')
    if [r['id'] for r in rows]!=list(range(1,49)) or any(len({r[k] for r in rows})!=48 for k in ('key','filePage','sourceUrl')):raise ValueError('panel_ids')
    if len({r['pair'] for r in rows})!=24:raise ValueError('pairs')
    used=set()
    for a,b in zip(rows[::2],rows[1::2]):
        if a['pair']!=b['pair'] or a['year']!=b['year'] or a['label']!='winner' or b['label']!='finalist' or type(a['rank']) is not int or not 1<=a['rank']<=15 or b['rank'] is not None:raise ValueError('pairs')
    for r in rows:
        ids={creator(r['author']),creator(r['uploader'])}
        if '' in ids or ids&used:raise ValueError('creator_duplicate')
        used.update(ids)
        if r['competition']!='WLM' or r['category']!='heritage_architecture' or r['license'] not in {'CC BY-SA 4.0','CC BY-SA 2.0'} or r.get('restrictions') or not r['author'] or not r['filePage'] or not r['awardPage']:raise ValueError('rights')
        if r['licenseUrl'].rstrip('/')!='https://creativecommons.org/licenses/by-sa/'+r['license'].split()[-1]:raise ValueError('license_url')
        if r['awardPage']!=f"https://commons.wikimedia.org/wiki/Commons:Wiki_Loves_Monuments_{r['year']}/Jury_report":raise ValueError('award_source')
        u=urllib.parse.urlsplit(r['sourceUrl'])
        if u.scheme!='https' or u.hostname not in HOSTS or u.username or u.password or u.port or not u.path.startswith('/wikipedia/commons/'):raise ValueError('source')
        if len(r['displayDimensions'])!=2 or not all(type(n) is int and 200<=n<=2100 for n in r['displayDimensions']) or max(r['displayDimensions'])<800:raise ValueError('dims')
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
        if list(im.size)!=row['displayDimensions']:raise ValueError('display_dimensions')
        im.thumbnail((800,800),Image.Resampling.LANCZOS)
        if max(im.size)!=800:raise ValueError('analysis_dimensions')
        out=io.BytesIO(); im.save(out,format='JPEG',quality=94,subsampling=0)
    return out.getvalue()
# Fixed literal classes only: never expose exception text, URLs, file paths or image bytes.
def failure_class(exc,stage):
    if stage=='download':
        if isinstance(exc,urllib.error.HTTPError):
            if exc.code in (404,410):return 'http_missing'
            if exc.code in (401,403):return 'http_denied'
            if exc.code in (429,502,503,504):return 'http_transient'
            return 'http_other'
        if isinstance(exc,(urllib.error.URLError,TimeoutError)):return 'transport'
        if isinstance(exc,ValueError) and str(exc) in ('not_jpeg','size','redirect','long_retry'):return str(exc)
        return 'download_failed'
    if stage=='transform':
        if isinstance(exc,(UnidentifiedImageError,Image.DecompressionBombError)):return 'decode_failed'
        if isinstance(exc,ValueError) and str(exc) in ('size','display_dimensions','analysis_dimensions'):return str(exc)
        return 'transform_failed'
    return 'local_write_failed'
def main():
    if pillow_version!='13.0.0':raise ValueError('pillow_version')
    rows=validate(json.loads(MAN.read_text()))
    root=Path(sys.argv[1]); root.mkdir(mode=0o700,parents=False,exist_ok=False)
    start=time.monotonic(); available=[];failed=[]
    for row in rows:
        if time.monotonic()-start>240:
            failed.append({'id':row['id'],'class':'deadline'});continue
        stage='download'
        try:
            data=download(row['sourceUrl']);stage='transform'
            out=transform(data,row);stage='write'
            f=root/f"{row['id']:03}.jpg";f.write_bytes(out);f.chmod(0o400)
            available.append(row['id'])
        except Exception as exc:
            failed.append({'id':row['id'],'class':failure_class(exc,stage)})
        time.sleep(2)
    (root/'available.json').write_text(json.dumps(available))
    print(json.dumps({'planned':len(rows),'acquired':len(available),'failed':failed},separators=(',',':')))
    if len(available)!=len(rows):raise SystemExit(2)
if __name__=='__main__':main()
