import copy,pathlib,sys,unittest
sys.path.insert(0,str(pathlib.Path(__file__).parents[1]))
import cross_host_capacity as module

def valid():
    return {'client':{'status':'PASS','actualPath':'Relay','phases':[{'phase':p,'actualPath':'Relay(private)'} for p in module.common.PHASES],'payloadBytes':{'download':270388,'upload':270388,'range':65537}},'denied':{'outcome':'server-denied-auth','tlsVerified':True},'recovered':{'outcome':'accepted','tlsVerified':True},'activeAtCapacity':2,'activeAfterDenial':2}
class Evidence(unittest.TestCase):
    def test_real_capacity_and_positive_product_required(self):
        module.validate_result(valid())
        for field,value in [('denied',{'outcome':'timeout','tlsVerified':True}),('recovered',{'outcome':'server-denied-auth','tlsVerified':True}),('activeAtCapacity',1),('activeAfterDenial',1)]:
            case=valid();case[field]=value
            with self.subTest(field=field),self.assertRaises(ValueError):module.validate_result(case)
        case=valid();case['client']['phases']=[]
        with self.assertRaises(ValueError):module.validate_result(case)
    def test_active_counts_are_accepts_minus_disconnects(self):
        from unittest.mock import patch
        with patch.object(module.common,'metrics',return_value=['relayserver_accepts_total 7','relayserver_disconnects_total 5']):self.assertEqual(module.active_connections(),2)
if __name__=='__main__':unittest.main()
