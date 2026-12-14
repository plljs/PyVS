// SPDX-License-Identifier: MIT
// Atomic publication between already-open directories; no hard-link permission is required.
#define _GNU_SOURCE
#include <jni.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <linux/fs.h>

static char *entry_name(JNIEnv *env, jbyteArray bytes) {
    if (bytes == NULL) { errno = EINVAL; return NULL; }
    jsize length = (*env)->GetArrayLength(env, bytes);
    if (length <= 0 || length > 255) { errno = EINVAL; return NULL; }
    char *name = calloc((size_t)length + 1, 1);
    if (name == NULL) { errno = ENOMEM; return NULL; }
    (*env)->GetByteArrayRegion(env, bytes, 0, length, (jbyte *)name);
    if ((*env)->ExceptionCheck(env)) { free(name); errno = ENOMEM; return NULL; }
    if (memchr(name, '\0', (size_t)length) != NULL || strchr(name, '/') != NULL ||
        strcmp(name, ".") == 0 || strcmp(name, "..") == 0) {
        free(name); errno = EINVAL; return NULL;
    }
    return name;
}

JNIEXPORT jint JNICALL Java_jensen_poem_cap_sandbox_PoemFileSystem_renameNoReplace(
    JNIEnv *env, jobject self, jint from_directory, jbyteArray from, jint to_directory, jbyteArray to) {
    (void)self;
    if (from_directory < 0 || to_directory < 0) return EBADF;
    char *source = entry_name(env, from);
    if (source == NULL) return errno;
    char *destination = entry_name(env, to);
    if (destination == NULL) { int error = errno; free(source); return error; }
    int result = (int)syscall(__NR_renameat2, from_directory, source, to_directory, destination, RENAME_NOREPLACE);
    int error = result == 0 ? 0 : errno;
    free(source);
    free(destination);
    return error;
}
