package app

import (
	"strings"
	"testing"

	"bork/internal/config"
	"bork/internal/invite"
	"bork/internal/peer"
)

func TestDiagnosticReportOmitsLocalPath(t *testing.T) {
	application := NewApp(config.AppConfig{FilePath: "/home/private-user/bork/config.yml"}, nil)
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
