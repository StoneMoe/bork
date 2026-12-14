package main

import (
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"runtime"
	"strings"

	"bork/internal/app"
	"bork/internal/config"
	"bork/internal/logging"
	"bork/internal/webassets"
)

func main() {
	prepareConsole(os.Args[1:])
	os.Exit(run(os.Args[1:]))
}

func run(args []string) int {
	flags := flag.NewFlagSet("bork", flag.ContinueOnError)
	flags.SetOutput(os.Stderr)
	showVersion := flags.Bool("version", false, "print version and exit")
	logToFile := flags.Bool("log-file", false, "also write logs to logs/bork.log in the Bork config directory for this run")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		fmt.Fprintf(os.Stderr, "bork: %v\n", err)
		return 2
	}
	if flags.NArg() != 0 {
		fmt.Fprintf(os.Stderr, "bork: unexpected positional arguments: %s\n", strings.Join(flags.Args(), " "))
		return 2
	}
	if *showVersion {
		fmt.Printf("bork %s\n", app.BuildVersion)
		return 0
	}

	cfg, err := config.LoadAppConfig()
	if err != nil {
		fmt.Fprintf(os.Stderr, "bork: %v\n", err)
		return 2
	}
	if err := cfg.EnsureFile(); err != nil {
		fmt.Fprintf(os.Stderr, "bork: %v\n", err)
		return 2
	}
	var handler slog.Handler = slog.NewTextHandler(os.Stderr, nil)
	if *logToFile {
		path := filepath.Join(filepath.Dir(cfg.FilePath), "logs", "bork.log")
		logFile, err := logging.Open(path)
		if err != nil {
			fmt.Fprintf(os.Stderr, "bork: persistent log unavailable: %v\n", err)
		} else {
			defer logFile.Close()
			cfg.LogPath = path
			// An invalid Windows console or a failed rotation must not silence the other output.
			handler = slog.NewMultiHandler(handler, slog.NewTextHandler(logFile, nil))
		}
	}
	logger := slog.New(handler)
	logger.Info("application starting", "version", app.BuildVersion, "os", runtime.GOOS, "arch", runtime.GOARCH)
	if err := app.RunGUI(cfg, webassets.Files, logger); err != nil {
		logger.Error("GUI stopped", "error", err)
		return 1
	}
	return 0
}
