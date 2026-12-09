PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
CARGO  ?= cargo

.PHONY: all build install uninstall clean

all: build

build:
	$(CARGO) build --release --locked

install:
	@test -f target/release/bloop -a -f target/release/bloopctl || \
		{ echo "Nothing built yet. Run 'make' first, then 'make install'."; exit 1; }
	install -Dm755 target/release/bloop $(DESTDIR)$(BINDIR)/bloop
	install -Dm755 target/release/bloopctl $(DESTDIR)$(BINDIR)/bloopctl

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/bloop $(DESTDIR)$(BINDIR)/bloopctl

clean:
	$(CARGO) clean