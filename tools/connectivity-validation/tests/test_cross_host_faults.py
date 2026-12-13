import unittest
import cross_host_faults as faults

class FaultEvidence(unittest.TestCase):
    def test_timeout_and_missing_phases_are_never_security_passes(self):
        with self.assertRaises(ValueError):faults.validate_phases([{'phase':'complete','status':'PASS'}],False)
        with self.assertRaises(ValueError):faults.validate_phases([{'phase':'revoke-active-bulk','evidence':{'futureAuthError':'timeout'}}],True)
    def test_cleanup_failure_never_reports_pass(self):
        self.assertFalse(faults.case_passed({'phaseComplete':True,'cleanup':[{'absent':False}]}))
        self.assertTrue(faults.case_passed({'phaseComplete':True,'cleanup':[{'absent':True}]}))
        self.assertFalse(faults.case_passed({'phaseComplete':False,'cleanup':[{'absent':True}]}))

class TopologyCommands(unittest.TestCase):
    def test_cli_keeps_three_existing_defaults_and_exposes_forward_explicitly(self):
        parser=faults.build_parser()
        args = ['--ssh-host', 'fixture', '--mac-ip', '192.168.50.10',
                '--linux-ip', '192.168.50.20', '--output', '/tmp/result.json']
        defaults = parser.parse_args(args)
        explicit = parser.parse_args([*args, '--topologies', 'mac-client-linux-direct'])
        self.assertEqual(defaults.topologies,['mac-client-linux-relay','linux-client-mac-relay','linux-client-mac-direct'])
        self.assertEqual(explicit.topologies,['mac-client-linux-direct'])

    def test_case_constructs_all_cross_machine_commands_with_correct_bind_and_route(self):
        import argparse,shutil
        from unittest.mock import patch
        args=type('Args',(),{'mac_ip':'192.168.50.10','linux_ip':'192.168.50.20'})()
        cases={
          'mac-client-linux-relay':('127.0.0.1:47651','127.0.0.1:47652','127.0.0.1:0',True),
          'linux-client-mac-relay':('127.0.0.1:47651','127.0.0.1:47652','127.0.0.1:0',True),
          'linux-client-mac-direct':('192.168.50.10:47651','192.168.50.20:47652','192.168.50.20:0',False),
          'mac-client-linux-direct':('192.168.50.20:47651','192.168.50.10:47652','192.168.50.10:0',False),
        }
        self.assertEqual(set(faults.TOPOLOGIES),set(cases))
        for topology,(target,sibling,client,relay) in cases.items():
            with self.subTest(topology=topology):
                case=faults.Case(argparse.Namespace(ssh_host='unused',mac_ip=args.mac_ip,linux_ip=args.linux_ip),topology,1)
                case.remote_case='/tmp/remote-case';case.remote_root='/remote/meerkat';case.relay_url='https://relay.invalid:19055/';commands=[]
                class Started:
                    def line(self):return b'fixture ready'
                case.start=lambda command,*_args,**_kwargs:commands.append(command) or Started()
                case.read=lambda *_args,**_kwargs:b'{}'
                target_remote=not topology.startswith('linux-client')
                try:
                    if target_remote:
                        with patch.object(faults.common,'ssh'):
                            case.host('target',True)
                    else:case.host('target',False)
                    if not target_remote:
                        with patch.object(faults.common,'ssh'):
                            case.host('sibling',True)
                    else:case.host('sibling',False)
                    client_command=case.client_command('/target.json','/sibling.json','/victim.json','/key')
                    self.assertEqual(commands[0][commands[0].index('--bind')+1],target)
                    self.assertEqual(commands[1][commands[1].index('--bind')+1],sibling)
                    self.assertEqual(client_command[client_command.index('--bind')+1],client)
                    self.assertEqual(client_command[client_command.index('--path')+1],'relay' if relay else 'direct')
                finally:shutil.rmtree(case.tmp)

class ProcessOwnership(unittest.TestCase):
    def test_reused_pid_is_reported_without_signaling_replacement(self):
        from unittest.mock import patch
        snapshot={'members':[{'pid':12345,'startTime':'original'}]}
        with patch.object(faults,'ps_rows',return_value={12345:{'pid':12345,'startTime':'replacement','state':'S'}}),patch.object(faults.os,'kill') as kill:
            value=faults.local_reap(snapshot)
        self.assertFalse(value['absent']);self.assertTrue(value['ownershipMismatch']);kill.assert_not_called()
    def test_census_error_propagates_instead_of_claiming_exit(self):
        from unittest.mock import patch
        with patch.object(faults,'ps_rows',side_effect=PermissionError('census denied')):
            with self.assertRaises(PermissionError):faults.local_snapshot(12345,'original',True)
    def test_zombie_is_gone_but_reused_pid_is_never_ignored(self):
        from unittest.mock import patch
        snapshot={'members':[{'pid':12345,'startTime':'original'}]}
        with patch.object(faults,'ps_rows',return_value={12345:{'pid':12345,'startTime':'original','state':'Z'}}),patch.object(faults.os,'kill') as kill:
            self.assertTrue(faults.local_reap(snapshot)['absent']);kill.assert_not_called()
    def test_descendant_census_precedes_graceful_host_stop(self):
        import subprocess
        from unittest.mock import Mock,patch
        p=faults.Process.__new__(faults.Process);p.remote=False;p.done=False;p.kind='host';p.started='original';p.startup_verified=True
        p.proc=Mock(pid=12345,returncode=0);p.proc.poll.return_value=None
        order=[]
        p.send=lambda _:order.append('stop')
        with patch.object(faults,'local_snapshot',side_effect=lambda *_:order.append('snapshot') or {'members':[]}),patch.object(faults,'local_reap',return_value={'absent':True}):
            self.assertTrue(p.stop()['absent'])
        self.assertEqual(order,['snapshot','stop'])

class RelayFaultOracle(unittest.TestCase):
    def test_control_request_timeout_does_not_prove_connection_interruption(self):
        phases=[{'phase':name,'evidence':{}} for name in ['provision-victim','role-change','revoke-active-bulk','stop-relay','relay-interrupted','relay-recovered','restart-host','host-offline-sibling-alive','host-recovered']]+[{'phase':'complete','status':'PASS'}]
        by={p['phase']:p for p in phases}
        by['role-change']['evidence']={'forbiddenCode':'forbidden','savedCredentials':True}
        by['revoke-active-bulk']['evidence']={'futureAuthError':'Unauthorized','hostAckBytes':65536,'sentFIN':False,'streamFailed':True}
        by['host-recovered']['evidence']={'oldEpoch':'old','newEpoch':'new','staleGrantError':'stale resource grant'}
        by['relay-interrupted']['evidence']={'controlError':'OutcomeUnknown(Timeout)','oldConnectionClosed':False}
        with self.assertRaises(ValueError):faults.validate_phases(phases,True)

class StartupOwnership(unittest.TestCase):
    def test_spawned_child_is_tracked_cleaned_and_case_retained_after_startup_census_failure(self):
        import argparse,shutil,subprocess,sys
        from unittest.mock import Mock,patch
        for failure in [PermissionError('startup census denied'),TimeoutError('work deadline during startup census')]:
            with self.subTest(failure=type(failure).__name__):
                case=faults.Case(argparse.Namespace(ssh_host='unused'),'mac-client-linux-relay',1)
                previous=Mock();previous.stop.return_value={'absent':True}
                case.children.append(previous)
                spawned=[];real_popen=subprocess.Popen
                def popen(*args,**kwargs):
                    child=real_popen(*args,**kwargs);spawned.append(child);return child
                def expired_census():
                    import time
                    with faults.common.WorkDeadline(.02):time.sleep(1)
                census_effect=expired_census if isinstance(failure,TimeoutError) else failure
                try:
                    with patch.object(faults.subprocess,'Popen',side_effect=popen),patch.object(faults,'ps_rows',side_effect=census_effect):
                        with self.assertRaises(type(failure)):
                            case.start([sys.executable,'-c','import time;time.sleep(20)'],'startup')
                    child=spawned[0]
                    case.cleanup()
                    self.assertEqual(len(case.children),2,'spawned child must be registered before fallible census')
                    self.assertIsNotNone(child.poll(),'registered child cleanup must be attempted')
                    self.assertEqual(case.value['status'],'FAIL')
                    self.assertTrue(case.tmp.exists(),'startup ownership failure cannot authorize case removal')
                    self.assertFalse(all(value.get('absent') for value in case.value['cleanup']))
                finally:
                    for child in spawned:
                        if child.poll() is None:child.terminate();child.wait(timeout=5)
                        for pipe in (child.stdin,child.stdout):
                            if pipe and not pipe.closed:pipe.close()
                    for log in case.logs:
                        if not log.closed:log.close()
                    if case.tmp.exists():shutil.rmtree(case.tmp)

class SpawnWindowOwnership(unittest.TestCase):
    def test_deadline_cannot_interrupt_child_handle_assignment_and_mask_is_restored(self):
        self.check_window('deadline')
    def test_exception_after_os_spawn_never_claims_not_started_or_removes_case(self):
        self.check_window('unknown')
    def check_window(self,mode):
        import argparse,shutil,signal,subprocess,sys,time
        from unittest.mock import Mock,patch
        case=faults.Case(argparse.Namespace(ssh_host='unused'),'mac-client-linux-relay',1)
        previous=Mock();previous.stop.return_value={'absent':True};case.children.append(previous)
        spawned=[];real_popen=subprocess.Popen
        original_mask=signal.pthread_sigmask(signal.SIG_BLOCK,set())
        def popen(*args,**kwargs):
            child=real_popen(*args,**kwargs);spawned.append(child)
            if mode=='unknown':raise RuntimeError('injected exception after OS child creation')
            signal.setitimer(signal.ITIMER_REAL,.01)
            time.sleep(.05)
            return child
        try:
            with patch.object(faults.subprocess,'Popen',side_effect=popen):
                with self.assertRaises(TimeoutError if mode=='deadline' else RuntimeError):
                    with faults.common.WorkDeadline(3):
                        case.start([sys.executable,'-c','import time;time.sleep(20)'],'spawn-window')
            self.assertEqual(signal.pthread_sigmask(signal.SIG_BLOCK,set()),original_mask)
            case.cleanup()
            self.assertTrue(case.tmp.exists(),'uncertain launch must retain private case')
            self.assertFalse(all(v.get('absent') for v in case.value['cleanup']))
            if mode=='deadline':
                self.assertIs(case.children[-1].proc,spawned[0],'pending deadline must be delivered only after handle assignment')
                self.assertIsNotNone(spawned[0].poll(),'registered direct child must be reaped')
            else:self.assertTrue(case.children[-1].launch_attempted)
        finally:
            for child in spawned:
                if child.poll() is None:child.terminate();child.wait(timeout=5)
                for pipe in (child.stdin,child.stdout):
                    if pipe and not pipe.closed:pipe.close()
            for log in case.logs:
                if not log.closed:log.close()
            if case.tmp.exists():shutil.rmtree(case.tmp)
