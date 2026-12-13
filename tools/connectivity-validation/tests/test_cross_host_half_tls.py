import pathlib,sys,socket,threading,unittest
sys.path.insert(0,str(pathlib.Path(__file__).parents[1]))
import cross_host_half_tls as module

class PendingSockets(unittest.TestCase):
    def test_actual_partial_records_remain_pending_and_eof_is_rejected(self):
        listener=socket.socket();listener.bind(('127.0.0.1',0));listener.listen(8)
        target=listener.getsockname();accepted=[];clients=[];ready=threading.Event();release=threading.Event();errors=[]
        def server():
            try:
                for _ in range(8):
                    peer,_=listener.accept();accepted.append(peer)
                    data=b''
                    while len(data)<len(module.PARTIAL_RECORD):data+=peer.recv(len(module.PARTIAL_RECORD)-len(data))
                    if data!=module.PARTIAL_RECORD:raise AssertionError('wrong bytes')
                ready.set();release.wait(5)
            except BaseException as error:errors.append(error);ready.set()
            finally:
                for peer in accepted:peer.close()
        thread=threading.Thread(target=server);thread.start()
        try:
            for _ in range(8):
                peer=socket.create_connection(target,timeout=2);clients.append(peer);peer.sendall(module.PARTIAL_RECORD)
            self.assertTrue(ready.wait(3));self.assertFalse(errors)
            module.verify_pending(clients,target)
            with self.assertRaises(ValueError):module.verify_pending(clients,target[:-1]+(target[1]+1,))
            release.set();thread.join(3)
            with self.assertRaises(ValueError):module.verify_pending(clients,target)
        finally:
            release.set()
            for peer in clients:peer.close()
            listener.close();thread.join(3)
        self.assertTrue(all(peer.fileno()==-1 for peer in clients))

    def test_missing_window_or_fresh_probe_cannot_pass(self):
        value={'client':{'status':'PASS','actualPath':'Relay','phases':[{'phase':p,'actualPath':'Relay(private)'} for p in module.common.PHASES],'payloadBytes':{'download':270388,'upload':270388,'range':65537}},'heldBeforeResume':8,'heldAfterBusiness':8,'partialRecordHex':module.PARTIAL_RECORD.hex(),'freshProbe':{'outcome':'accepted','tlsVerified':True}}
        module.validate_result(value)
        for name,replacement in [('heldBeforeResume',7),('heldAfterBusiness',0),('partialRecordHex',''),('freshProbe',{'outcome':'timeout','tlsVerified':True})]:
            changed={**value,name:replacement}
            with self.subTest(name=name),self.assertRaises(ValueError):module.validate_result(changed)
if __name__=='__main__':unittest.main()
