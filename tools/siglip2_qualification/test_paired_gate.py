import unittest,numpy as np
import paired_gate as g
class Gate(unittest.TestCase):
 def make(self):
  pix=np.zeros((3,3,224,224),np.float32);pix[:,0,0,0]=1
  tok=np.array([[2,3]+[0]*62,[6,1]+[0]*62,[8]*63+[1]],np.int64)
  images=np.zeros((3,768),np.float32);texts=images.copy()
  for i in range(3):images[i,i]=2+i;texts[i,i]=3+i
  return dict(pixels=pix,input_ids=tok,image_features=images,text_features=texts)
 def test_valid(self):
  a=self.make();r=g.compare(a,{k:v.copy() for k,v in a.items()});self.assertTrue(r['pass'])
  self.assertEqual(r['robust_top1_count'],3)
 def test_wrong_token_ids_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['input_ids'][0,0]=9
  self.assertFalse(g.compare(a,b)['pass'])
 def test_wrong_image_pixels_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['pixels'][0,0,0,0]=0
  self.assertFalse(g.compare(a,b)['pass'])
 def test_wrong_dtype_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['text_features']=b['text_features'].astype(np.float16)
  self.assertFalse(g.compare(a,b)['pass'])
 def test_nan_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['image_features'][0,0]=float('nan')
  self.assertFalse(g.compare(a,b)['pass'])
 def test_zero_norm_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['text_features'][0]=0
  self.assertFalse(g.compare(a,b)['pass'])
 def test_wrong_feature_space_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['image_features'][0]=0;b['image_features'][0,1]=1
  self.assertFalse(g.compare(a,b)['pass'])
 def test_raw_output_scale_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['text_features']*=2
  self.assertFalse(g.compare(a,b)['pass'])
 def test_wrong_shape_fail(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['image_features']=b['image_features'][:,:767]
  self.assertFalse(g.compare(a,b)['pass'])
 def test_unstable_tie_not_claimed(self):
  a=self.make();a['image_features'][1]=a['image_features'][0]
  r=g.compare(a,{k:v.copy() for k,v in a.items()});self.assertTrue(r['pass']);self.assertLess(r['robust_top1_count'],3)
 def test_allow_small_numeric_delta(self):
  a=self.make();b={k:v.copy() for k,v in a.items()};b['image_features'][0,5]=.00001
  self.assertTrue(g.compare(a,b)['pass'])
 def test_bounds_fail(self):
  a=self.make();a['input_ids'][1,0]=256000;self.assertFalse(g.compare(a,a)['pass'])
if __name__=='__main__':unittest.main()

