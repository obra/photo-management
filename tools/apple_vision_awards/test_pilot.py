import unittest,json,copy,io
from PIL import Image
from acquire import validate,transform,MAN
from run_pilot import scrub_report,compare
class Tests(unittest.TestCase):
    def setUp(self):
        self.panel=json.loads(MAN.read_text())
        self.ids=[1,2]
        self.base={'revision':1,'mode':'default','deviceAvailable':True,'rows':[{'id':i,'pass':p,'status':'ok','score':.4,'utility':False,'ms':3} for p in (1,2) for i in self.ids]}
    def parse(self,x):return scrub_report(json.dumps(x).encode(),'default',self.ids)
    def test_panel(self):
        p=validate(self.panel)
        self.assertEqual(len(p),47)
        self.assertEqual(sum(row['matched'] for row in p),28)
        s=compare([{'id':r['id'],'pass':j,'score':r['nimaScore']/10,'utility':False,'ms':3,'status':'ok'} for r in p for j in (1,2)],p)
        self.assertEqual((s['matchedPairs'],s['nimaWins'],s['nimaLosses'],s['repeatCoverage']),(14,8,6,47))
    def test_bad_source(self):
        for bad in ['https://example.com/wikipedia/commons/x','http://thumb.wikimedia.org/wikipedia/commons/x','https://a@thumb.wikimedia.org/wikipedia/commons/x']:
            p=copy.deepcopy(self.panel);p[0]['sourceUrl']=bad
            with self.assertRaises(ValueError):validate(p)
    def test_bad_rights(self):
        p=copy.deepcopy(self.panel);p[0]['license']='all rights reserved'
        with self.assertRaises(ValueError):validate(p)
    def test_transform(self):
        f=io.BytesIO(); Image.new('RGB',(960,640),(181,82,3)).save(f,format='JPEG')
        row={'downloadedDimensions':[960,640],'analysisDimensions':[800,533]}
        with Image.open(io.BytesIO(transform(f.getvalue(),row))) as result:self.assertEqual(result.size,(800,533))
        row['analysisDimensions']=[800,500]
        with self.assertRaises(ValueError):transform(f.getvalue(),row)
    def test_valid_reports(self):
        self.assertEqual(self.parse(self.base),self.base)
        self.assertFalse(self.parse({'revision':1,'mode':'default','deviceAvailable':False,'rows':[]})['deviceAvailable'])
    def test_bad_reports(self):
        for delta in ({'score':float('nan')},{'utility':1},{'score':1.01},{'ms':-1},{'path':'/tmp/hidden'},{'id':23},{'status':'secret'},{'score':[0,1]}):
            p=copy.deepcopy(self.base);p['rows'][0].update(delta)
            with self.assertRaises(ValueError):self.parse(p)
        for edit in ('duplicate','missing','unexpected'):
            p=copy.deepcopy(self.base)
            if edit=='duplicate':p['rows'][0]=p['rows'][1]
            if edit=='missing':p['rows'].pop()
            if edit=='unexpected':p['rawTensor']=[0]
            with self.assertRaises(ValueError):self.parse(p)
    def test_partial_no_observation(self):
        p=copy.deepcopy(self.base);p['rows'][0]={'id':1,'pass':1,'status':'no_observation','ms':2}
        self.assertEqual(self.parse(p),p)
if __name__=='__main__':unittest.main()
