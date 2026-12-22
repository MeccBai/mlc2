// 64-bit POSIX ABI. pthread_t and opaque pointer arguments occupy one word.
int32_t pthread_create(uint64_t *thread, uint64_t attributes, uint64_t entry, uint64_t context);
int32_t pthread_join(uint64_t thread, uint64_t result);

int32_t pthread_mutex_init(uint64_t *lock, uint64_t attributes);
int32_t pthread_mutex_destroy(uint64_t *lock);
int32_t pthread_mutex_lock(uint64_t *lock);
int32_t pthread_mutex_unlock(uint64_t *lock);
int32_t pthread_key_create(uint32_t *key, uint64_t destructor);
int32_t pthread_setspecific(uint32_t key, uint64_t value);
uint64_t pthread_getspecific(uint32_t key);

int32_t pthread_rwlock_init(uint64_t *lock, uint64_t attributes);
int32_t pthread_rwlock_destroy(uint64_t *lock);
int32_t pthread_rwlock_rdlock(uint64_t *lock);
int32_t pthread_rwlock_wrlock(uint64_t *lock);
int32_t pthread_rwlock_unlock(uint64_t *lock);
int32_t usleep(uint32_t microseconds);
