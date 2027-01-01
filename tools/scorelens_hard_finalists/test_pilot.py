import json,unittest,copy,io
from pathlib import Path
from PIL import Image
from acquire import validate,transform,MAN,failure_class
import report
from score_edge import edge_size, DOMAINS
class Tests(unittest.TestCase):
    def setUp(self):
        self.panel=json.loads(MAN.read_text());self.ids=[1,2]
        self.base={'strictLoad':True,'loadMs':20,'rows':[{'id':i,'pass':p,'domain':o,'status':'ok','score':5.1,'ms':3.2} for i in self.ids for p in (1,2) for o in DOMAINS]}
    def parse(self,x):return report.validate(json.dumps(x).encode(),self.ids)
    def test_panel(self):
        p=validate(self.panel);self.assertEqual(len(p),48)
        scores={r['id']:8 if r['label']=='winner' else 4 for r in p}
        x,strata=report.matched_eval(scores,p)
        self.assertEqual(x['pairedAgreement'],1)
        self.assertEqual(x['equalEditionAuc'],1)
        self.assertEqual(x['pooledAuc'],1)
        self.assertEqual(x['orientationSensitivity']['nPairs'],23)
        self.assertEqual(report.paired_bootstrap(strata,n=100)['pairedAgreement95'],[1,1])
        self.assertEqual([x['editions'][str(k)]['nPairs'] for k in report.EDITIONS],[10,8,6])
        ties={r['id']:5 for r in p};x,_=report.matched_eval(ties,p)
        self.assertEqual(x['pairedAgreement'],.5);self.assertEqual(x['equalEditionAuc'],.5);self.assertEqual(x['ties'],24)
    def test_partial_pair(self):
        p=validate(self.panel);scores={r['id']:5 for r in p[1:]}
        x,strata=report.matched_eval(scores,p)
        self.assertIsNone(x['pairedAgreement']);self.assertIsNone(x['equalEditionAuc']);self.assertFalse(x['complete']);self.assertEqual(x['nPairs'],23)
        self.assertIsNone(report.paired_bootstrap(strata,n=10))
    def test_mismatched_pair(self):
        q=copy.deepcopy(self.panel);q[1]['pair']=q[3]['pair']
        with self.assertRaises(ValueError):validate(q)
    def test_creator_duplicate(self):
        q=copy.deepcopy(self.panel);q[1]['author']=q[0]['author']
        with self.assertRaises(ValueError):validate(q)
    def test_edge_size(self):
        self.assertEqual(edge_size(800,533),(352,544))
        self.assertEqual(edge_size(533,800),(544,352))
        self.assertEqual(edge_size(800,800),(448,448))
        for w,h in [(1,7000),(7000,1),(333,777),(600,400)]:
            a,b=edge_size(w,h);self.assertTrue(a*b<=200704 and a%32==b%32==0)
    def test_bad_right(self):
        q=copy.deepcopy(self.panel);q[0]['license']='all rights reserved'
        with self.assertRaises(ValueError):validate(q)
    def test_display(self):
        b=io.BytesIO();Image.new('RGB',(960,640),(41,100,59)).save(b,format='JPEG')
        q={'displayDimensions':[960,640]}
        with Image.open(io.BytesIO(transform(b.getvalue(),q))) as im:self.assertEqual(im.size,(800,533))
    def test_acquisition_failure_diagnostic(self):
        import urllib.error
        from PIL import UnidentifiedImageError
        for e,stage,expected in [
            (urllib.error.HTTPError('secret-url',404,'secret',{},None),'download','http_missing'),
            (urllib.error.HTTPError('secret-url',403,'secret',{},None),'download','http_denied'),
            (urllib.error.HTTPError('secret-url',429,'secret',{},None),'download','http_transient'),
            (urllib.error.HTTPError('secret-url',500,'secret',{},None),'download','http_other'),
            (urllib.error.URLError('secret-url'),'download','transport'),
            (TimeoutError('secret-url'),'download','transport'),
            (ValueError('not_jpeg'),'download','not_jpeg'),
            (ValueError('secret-url'),'download','download_failed'),
            (ValueError('display_dimensions'),'transform','display_dimensions'),
            (UnidentifiedImageError('secret-url'),'transform','decode_failed'),
            (OSError('secret-path'),'transform','transform_failed'),
            (OSError('secret-path'),'write','local_write_failed')]:
            self.assertEqual(failure_class(e,stage),expected)
            self.assertNotIn('secret',failure_class(e,stage))
    def test_acquisition_main_no_partial_success(self):
        import acquire,contextlib,tempfile,sys
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)/'images';out=io.StringIO()
            count=[0]
            def fake_download(_):
                count[0]+=1
                if count[0]==17:raise ValueError('not_jpeg')
                return b'synthetic'
            with patch.object(sys,'argv',['acquire.py',str(root)]),patch.object(acquire,'download',side_effect=fake_download),patch.object(acquire,'transform',return_value=b'fixture'),patch.object(acquire.time,'sleep'),contextlib.redirect_stdout(out):
                with self.assertRaises(SystemExit) as cm:acquire.main()
            self.assertEqual(cm.exception.code,2)
            self.assertEqual(json.loads(out.getvalue()),{'planned':48,'acquired':47,'failed':[{'id':17,'class':'not_jpeg'}]})
            self.assertNotIn(17,json.loads((root/'available.json').read_text()))
    def test_reports(self):
        self.assertEqual(self.parse(self.base),self.base)
        self.assertEqual(self.parse({'status':'strict_schema'}),{'status':'strict_schema'})
    def test_reject(self):
        for change in ({'score':float('nan')},{'score':10.5},{'ms':-1},{'domain':'secret'},{'path':'/tmp/private'},{'id':50},{'score':[1,2]}):
            q=copy.deepcopy(self.base);q['rows'][0].update(change)
            with self.assertRaises(ValueError):self.parse(q)
        for change in ('duplicate','missing','tensor'):
            q=copy.deepcopy(self.base)
            if change=='duplicate':q['rows'][0]=q['rows'][1]
            if change=='missing':q['rows'].pop()
            if change=='tensor':q['vector']=[0]
            with self.assertRaises(ValueError):self.parse(q)
    def test_partial(self):
        q=copy.deepcopy(self.base);q['rows'][0]={'id':1,'pass':1,'domain':'tad66k','status':'inference_failed'}
        self.assertEqual(self.parse(q),q)
if __name__=='__main__':unittest.main()
