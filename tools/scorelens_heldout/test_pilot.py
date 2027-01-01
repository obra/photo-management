import json,unittest,copy,io
from pathlib import Path
from PIL import Image
from acquire import validate,transform,MAN
import report
from score_edge import edge_size, DOMAINS
class Tests(unittest.TestCase):
    def setUp(self):
        self.panel=json.loads(MAN.read_text());self.ids=[1,2]
        self.base={'strictLoad':True,'loadMs':20,'rows':[{'id':i,'pass':p,'domain':o,'status':'ok','score':5.1,'ms':3.2} for i in self.ids for p in (1,2) for o in DOMAINS]}
    def parse(self,x):return report.validate(json.dumps(x).encode(),self.ids)
    def test_panel(self):
        p=validate(self.panel)
        self.assertEqual(len(p),50)
        scores={r['id']:r['nimaScore'] for r in p}
        x,strata=report.macro_eval(scores,p)
        self.assertAlmostEqual(x['equalGenreAuc'],.74219,places=4)
        self.assertAlmostEqual(x['pooledAuc'],.736111,places=5)
        self.assertEqual(x['equalGenreDelta'],0)
        self.assertEqual(report.paired_bootstrap(strata,n=100)['pairedDelta95'],[0,0])
        self.assertEqual([(x['genres'][k]['nAward'],x['genres'][k]['nOrdinary']) for k in report.GENRES],[(6,12),(6,11),(6,9)])
    def test_partial_genre(self):
        p=validate(self.panel)
        scores={r['id']:r['nimaScore'] for r in p if r['category']!='macro'}
        x,strata=report.macro_eval(scores,p)
        self.assertIsNone(x['equalGenreAuc'])
        self.assertIsNone(report.paired_bootstrap(strata,n=10))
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
        q={'downloadedDimensions':[960,640],'analysisDimensions':[800,533]}
        with Image.open(io.BytesIO(transform(b.getvalue(),q))) as im:self.assertEqual(im.size,(800,533))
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
