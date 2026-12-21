"""sangok 12-21: first HELLO write budget is 5 s until the Jetson has answered once."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "third_party/jetlink"))
from jetlink.transport import ffs  # noqa: E402


def bare(answered):
  t = ffs.FfsTransport.__new__(ffs.FfsTransport)
  t._peer_answered = answered
  return t


def test_first_write_is_short(monkeypatch):
  monkeypatch.setattr(ffs.os.path, "exists", lambda p: False)
  assert bare(False)._initial_write_timeout() == ffs.FIRST_WRITE_TIMEOUT == 5.0


def test_after_reply_keeps_upstream_budget(monkeypatch):
  monkeypatch.setattr(ffs.os.path, "exists", lambda p: False)
  assert bare(True)._initial_write_timeout() == ffs.WRITE_TIMEOUT == 15.0


def test_off_switch_restores_15s(monkeypatch):
  monkeypatch.setattr(ffs.os.path, "exists", lambda p: p == ffs.FAST_HELLO_OFF)
  assert bare(False)._initial_write_timeout() == ffs.WRITE_TIMEOUT


def test_object_without_flag_is_upstream_behaviour():
  t = ffs.FfsTransport.__new__(ffs.FfsTransport)
  assert t._initial_write_timeout() == ffs.WRITE_TIMEOUT


def test_send_deadline_still_wins(monkeypatch):
  monkeypatch.setattr(ffs.os.path, "exists", lambda p: False)
  t = bare(False)
  t._send_deadline = None
  assert t._write_timeout(t._initial_write_timeout()) == 5.0
