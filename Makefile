CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2
SAN_FLAGS ?= -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=address,undefined

.PHONY: test test-sanitize test-compiler test-all clean

test: build/test_bamm
	./build/test_bamm

test-compiler:
	cargo test

test-all: test test-sanitize test-compiler

build/test_bamm: bamm.c bamm.h tests/test_bamm.c
	mkdir -p build
	$(CC) $(CFLAGS) -I. bamm.c tests/test_bamm.c -o $@

test-sanitize: build/test_bamm_san
	./build/test_bamm_san

build/test_bamm_san: bamm.c bamm.h tests/test_bamm.c
	mkdir -p build
	$(CC) $(SAN_FLAGS) -I. bamm.c tests/test_bamm.c -o $@

clean:
	rm -rf build target
