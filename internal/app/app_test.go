package app

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"bork/internal/config"
	"bork/internal/invite"
	"bork/internal/peer"
)

func TestDiagnosticsWithFileLoggingDisabled(t *testing.T) {
	dir := t.TempDir()
	application := NewApp(config.AppConfig{FilePath: filepath.Join(dir, "config.yml")}, nil)
	close(application.startupDone)
	if application.snapshot().Diagnostics.LogPath != "" {
		t.Fatal("diagnostics advertised an inactive log file")
	}
	if _, err := application.GetDiagnosticReport(); err != nil {
		t.Fatal(err)
	}
	if err := application.OpenLogDirectory(); err == nil {
		t.Fatal("log directory opened without file logging")
	}
	if _, err := os.Stat(filepath.Join(dir, "logs")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("diagnostics should leave the log directory absent, got %v", err)
	}
}

func TestDiagnosticReportOmitsLocalPath(t *testing.T) {
	application := NewApp(config.AppConfig{LogPath: "/home/private-user/bork/logs/bork.log"}, nil)
	close(application.startupDone)
	application.lastDiagnostics.PortMappingError = "gateway unavailable"
	report, err := application.GetDiagnosticReport()
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(report, "private-user") || !strings.Contains(report, "gateway unavailable") {
		t.Fatalf("unexpected shared diagnostics: %s", report)
	}
	if application.snapshot().Diagnostics.LogPath == "" {
		t.Fatal("local diagnostics lost the log path")
	}
}

func TestSnapshotScopesPeerIDToRoom(t *testing.T) {
	application := NewApp(config.AppConfig{}, nil)
	if state := application.snapshot(); state.Room != nil {
		t.Fatal("lobby snapshot contains a room identity")
	}

	roomInvite, err := invite.New("test room")
	if err != nil {
		t.Fatal(err)
	}
	first, err := peer.NewClient(roomInvite, application.config.Network.Options(), nil)
	if err != nil {
		t.Fatal(err)
	}
	application.room = &roomSession{client: first}
	firstState := application.snapshot()
	if firstState.Room == nil || firstState.Room.PeerID != first.PeerID() {
		t.Fatal("active room snapshot is missing its PeerID")
	}

	application.room.stopping = true
	if state := application.snapshot(); state.Room != nil {
		t.Fatal("stopping room retained its PeerID")
	}
	application.room = nil
	second, err := peer.NewClient(roomInvite, application.config.Network.Options(), nil)
	if err != nil {
		t.Fatal(err)
	}
	application.room = &roomSession{client: second}
	if secondState := application.snapshot(); secondState.Room == nil || secondState.Room.PeerID == firstState.Room.PeerID {
		t.Fatal("new room membership reused the previous PeerID")
	}
}
