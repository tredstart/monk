CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2
SAN_FLAGS ?= -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=address,undefined

.PHONY: test test-sanitize test-compiler test-all install clean

PREFIX ?= /usr/local
DESTDIR ?=
CARGO_TARGET_DIR ?= target

test: build/test_bamm build/test_bamm_profile
	./build/test_bamm
	BAMM_PROFILE_OUT=build/test_bamm_profile.tsv ./build/test_bamm_profile

test-compiler:
	cargo test

test-all: test test-sanitize test-compiler

build/test_bamm: bamm.c bamm.h tests/test_bamm.c
	mkdir -p build
	$(CC) $(CFLAGS) -DBAMM_TEST -I. bamm.c tests/test_bamm.c -o $@

build/test_bamm_profile: bamm.c bamm.h tests/test_bamm.c
	mkdir -p build
	$(CC) $(CFLAGS) -DBAMM_TEST -DBAMM_PROFILE -I. bamm.c tests/test_bamm.c -o $@

test-sanitize: build/test_bamm_san
	./build/test_bamm_san

build/test_bamm_san: bamm.c bamm.h tests/test_bamm.c
	mkdir -p build
	$(CC) $(SAN_FLAGS) -DBAMM_TEST -I. bamm.c tests/test_bamm.c -o $@

build/bamm.o: bamm.c bamm.h
	mkdir -p build
	$(CC) $(CFLAGS) -fPIC -c bamm.c -o $@.tmp
	mv $@.tmp $@

build/bamm-prof.o: bamm.c bamm.h
	mkdir -p build
	$(CC) $(CFLAGS) -DBAMM_PROFILE -g -fPIC -c bamm.c -o $@.tmp
	mv $@.tmp $@

build/monk-profile: scripts/monk-profile.mk build/bamm.o
	cargo build --release --target-dir "$(CARGO_TARGET_DIR)"
	MONK_HOME="$(CURDIR)" "$(CARGO_TARGET_DIR)/release/monk" scripts/monk-profile.mk

install: build/bamm.o build/bamm-prof.o build/monk-profile
	cargo build --release --target-dir "$(CARGO_TARGET_DIR)"
	install -d $(DESTDIR)$(PREFIX)/bin
	install -d $(DESTDIR)$(PREFIX)/lib/monk/core
	install -m 755 $(CARGO_TARGET_DIR)/release/monk $(DESTDIR)$(PREFIX)/bin/monk
	install -m 755 build/monk-profile $(DESTDIR)$(PREFIX)/bin/monk-profile
	install -m 644 bamm.c bamm.h $(DESTDIR)$(PREFIX)/lib/monk/
	install -m 644 build/bamm.o build/bamm-prof.o $(DESTDIR)$(PREFIX)/lib/monk/
	install -m 644 core/*.mk $(DESTDIR)$(PREFIX)/lib/monk/core/

clean:
	rm -rf build target
