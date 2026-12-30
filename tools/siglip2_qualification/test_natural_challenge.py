import math,unittest
from pathlib import Path
from natural_challenge import metrics,QUERIES

class FrozenChallengeTests(unittest.TestCase):
    def ideal(self):
        rows=[]
        for _,targets,_ in QUERIES:
            row=[.01]*8
            if targets:
                row[targets[-1]]=.40
                if len(targets)>1:row[targets[0]]=.39
            rows.append(row)
        return rows
    def test_perfect_positive_and_absence(self):
        m=metrics(self.ideal())
        self.assertEqual((m['positive_queries'],m['absence_queries'],m['top1'],m['top3'],m['mrr']),(10,3,10,10,1))
        p=m['abstention_operating_points'][0]
        self.assertEqual((p['accepted'],p['correct_positive'],p['false_absence_accepts'],p['abstained_absence']),(10,10,0,3))
    def test_hard_negative_and_absence_are_not_success(self):
        rows=self.ideal()
        rows[0][1]=.60
        rows[10][6]=.55
        m=metrics(rows)
        self.assertEqual((m['top1'],m['top3'],m['hard_negative_errors']),(9,10,1))
        p=m['abstention_operating_points'][0]
        self.assertEqual((p['correct_positive'],p['wrong_positive'],p['false_absence_accepts']),(9,1,1))
    def test_relevant_tie_and_threshold_abstention(self):
        rows=self.ideal()
        rows[0][1]=.40
        m=metrics(rows)
        self.assertEqual(m['top1'],10) # deterministic slot ordering
        self.assertEqual(m['hard_negative_errors'],1) # no unwarranted confidence
        self.assertEqual(m['abstention_operating_points'][1]['abstained_positive'],1)
    def test_malformed_rejected(self):
        rows=self.ideal()
        with self.assertRaises(ValueError):metrics(rows[:-1])
        for bad in (float('nan'),float('inf'),1.1,True,'0.3'):
            rows[0][0]=bad
            with self.assertRaises(ValueError):metrics(rows)
    def test_fixture_slots_and_licensing(self):
        import json
        from PIL import Image
        folder=Path(__file__).resolve().parent/'natural_photos'
        m=json.loads((folder/'SOURCES.json').read_text())
        self.assertEqual([r['slot'] for r in m],list(range(8)))
        for row in m:
            self.assertIn(row['license'],('CC0','PD-self'))
            with Image.open(folder/row['file']) as im:
                self.assertEqual(im.format,'JPEG')
                self.assertEqual(list(im.size),row['derivative_size'])
                self.assertLessEqual(max(im.size),768)
                self.assertFalse(im.getexif())
            self.assertTrue(row['source_page'].startswith('https://commons.wikimedia.org/wiki/File:'))

if __name__=='__main__':unittest.main()
