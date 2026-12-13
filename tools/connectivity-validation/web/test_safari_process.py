import unittest
from safari_process import select_automation_webcontent
class AttributionTests(unittest.TestCase):
    def test_unique_new_unrelated_process_is_not_ownership(self):
        # Automation may reuse PID 10 while an unrelated app creates PID 20.
        with self.assertRaises(RuntimeError):
            select_automation_webcontent({10}, {10, 20})
    def test_no_new_process_is_not_ownership(self):
        with self.assertRaises(RuntimeError):
            select_automation_webcontent({10}, {10})
if __name__ == '__main__': unittest.main()
