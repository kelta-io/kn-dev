/*
 * kn_infra.rate_clock_sample_v1(): one sample of the database host's CLOCK_BOOTTIME, the ABI of
 * kn-dev spec p2/18-clock-source-contract §3. It reads the kernel and writes nothing. A failed
 * read answers healthy = false, and Core closes finite admission; there is no fallback clock.
 */
#include "postgres.h"

#include <fcntl.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include "access/htup_details.h"
#include "fmgr.h"
#include "funcapi.h"
#include "utils/builtins.h"

PG_MODULE_MAGIC;

#define ABI_VERSION 1
#define SOURCE_FINGERPRINT "kn_rate_clock-1.0-linux-boottime"
#define DOMAIN_ID "linux-boottime"
#define BOOT_ID_PATH "/proc/sys/kernel/random/boot_id"
#define BOOT_ID_LENGTH 36
#define AUTHORITY_TERM 1
/* The kernel's adjtimex limit on a slewed clock is 500 ppm; twice that leaves a margin. */
#define DRIFT_PPM 1000
#define NS_PER_SECOND INT64CONST(1000000000)
#define COLUMNS 10

/* The kernel's boot id; false when it cannot be read. A new boot is a new continuity epoch. */
static bool
read_boot_id(char *buffer)
{
	int			file = open(BOOT_ID_PATH, O_RDONLY | O_CLOEXEC);
	ssize_t		length;

	if (file < 0)
		return false;
	length = read(file, buffer, BOOT_ID_LENGTH);
	close(file);
	if (length != BOOT_ID_LENGTH)
		return false;
	buffer[BOOT_ID_LENGTH] = '\0';
	return true;
}

/* `spec` in nanoseconds; false when it is negative or does not fit. */
static bool
to_ns(const struct timespec *spec, int64 *ns)
{
	if (spec->tv_sec < 0 || spec->tv_nsec < 0 || spec->tv_sec > PG_INT64_MAX / NS_PER_SECOND - 1)
		return false;
	*ns = (int64) spec->tv_sec * NS_PER_SECOND + spec->tv_nsec;
	return true;
}

PG_FUNCTION_INFO_V1(kn_rate_clock_sample_v1);

Datum
kn_rate_clock_sample_v1(PG_FUNCTION_ARGS)
{
	TupleDesc	descriptor;
	Datum		values[COLUMNS];
	bool		nulls[COLUMNS];
	char		boot_id[BOOT_ID_LENGTH + 1] = "unknown";
	struct timespec tick_spec;
	struct timespec resolution_spec;
	int64		tick = 0;
	int64		resolution = 1;
	bool		supported;
	bool		healthy;

	if (get_call_result_type(fcinfo, NULL, &descriptor) != TYPEFUNC_COMPOSITE)
		ereport(ERROR,
				(errcode(ERRCODE_FEATURE_NOT_SUPPORTED),
				 errmsg("rate_clock_sample_v1 must return a record")));
	descriptor = BlessTupleDesc(descriptor);

	supported = clock_getres(CLOCK_BOOTTIME, &resolution_spec) == 0
		&& to_ns(&resolution_spec, &resolution)
		&& resolution > 0;
	healthy = supported
		&& read_boot_id(boot_id)
		&& clock_gettime(CLOCK_BOOTTIME, &tick_spec) == 0
		&& to_ns(&tick_spec, &tick);

	memset(nulls, 0, sizeof(nulls));
	values[0] = Int32GetDatum(ABI_VERSION);
	values[1] = CStringGetTextDatum(SOURCE_FINGERPRINT);
	values[2] = CStringGetTextDatum(DOMAIN_ID);
	values[3] = CStringGetTextDatum(boot_id);
	values[4] = Int64GetDatum(AUTHORITY_TERM);
	values[5] = Int64GetDatum(tick);
	values[6] = Int64GetDatum(resolution);
	values[7] = Int64GetDatum(DRIFT_PPM);
	values[8] = BoolGetDatum(supported);
	values[9] = BoolGetDatum(healthy);
	PG_RETURN_DATUM(HeapTupleGetDatum(heap_form_tuple(descriptor, values, nulls)));
}
