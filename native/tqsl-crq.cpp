// License: GNU AGPL v3 (LICENSE), with the additional permission in LICENSE-EXCEPTION.txt to link with tqsllib.
// tqsl-crq: headless helper around tqsllib for the jobs TQSL only offers in its GUI.
//
//   tqsl-crq request <out.tq5>      create a callsign certificate request (new key pair)
//   tqsl-crq list                   list certificates in the TQSL store (call, serial, dates, status)
//   tqsl-crq export <out.p12> [call] back up the active certificate (of call) and its private key as PKCS#12
//   tqsl-crq import <file>          install a .tq6 from ARRL, or a .p12 backup (TQSL's own -i opens a dialog)
//   tqsl-crq sign <in.adi> <out.tq8> <location> <call>
//                                   sign an ADIF log for LoTW (the caller gzips and uploads it). TQSL 2.8 itself
//                                   builds a progress dialog even in batch mode and crashes without a window.
//                                   Exit 0 all signed, 8 none signed, 9 some skipped, 5 key error, 15 wrong
//                                   passphrase, 6 input error (TQSL's own exit codes); "signed=N skipped=M" on stdout.
//
// Inputs come from environment variables so no secret ever appears on a command line:
//   TQSLDIR             TQSL data directory (keys, certs, station_data)
//   CRQ_CALL CRQ_NAME CRQ_ADDR1 [CRQ_ADDR2] CRQ_CITY CRQ_STATE CRQ_ZIP [CRQ_COUNTRY=USA]
//   CRQ_EMAIL CRQ_DXCC CRQ_NOT_BEFORE (YYYY-MM-DD) [CRQ_NOT_AFTER]
//   TQSL_KEY_PASSWORD   passphrase that encrypts the new private key (request) / unlocks it (export)
//   P12_PASSWORD        passphrase for the exported .p12 (export)
//
// SPDX-License-Identifier: AGPL-3.0-only

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#ifndef __APPLE__
#include <sys/resource.h>
#endif

#include "tqsllib.h"
#include "tqslerrno.h"
#include "tqslconvert.h"

static const char *env(const char *name, bool required = true) {
	const char *v = getenv(name);
	if ((v == nullptr || *v == '\0') && required) {
		fprintf(stderr, "tqsl-crq: missing environment variable %s\n", name);
		exit(2);
	}
	return v ? v : "";
}

static int fail(const char *what) {
	fprintf(stderr, "tqsl-crq: %s: %s\n", what, tqsl_getErrorString());
	return 1;
}

static void copy(char *dst, size_t size, const char *src) {
	strncpy(dst, src, size - 1);
	dst[size - 1] = '\0';
}

static int cmd_request(const char *out) {
	TQSL_CERT_REQ crq;
	memset(&crq, 0, sizeof crq);

	int n = 0;
	if (tqsl_getNumProviders(&n) || n < 1)
		return fail("no certificate provider in TQSL config");
	TQSL_PROVIDER prov;
	if (tqsl_getProvider(0, &prov))
		return fail("reading provider");
	copy(crq.providerName, sizeof crq.providerName, prov.organizationName);
	copy(crq.providerUnit, sizeof crq.providerUnit, prov.organizationalUnitName);

	copy(crq.callSign, sizeof crq.callSign, env("CRQ_CALL"));
	copy(crq.name, sizeof crq.name, env("CRQ_NAME"));
	copy(crq.address1, sizeof crq.address1, env("CRQ_ADDR1"));
	copy(crq.address2, sizeof crq.address2, env("CRQ_ADDR2", false));
	copy(crq.city, sizeof crq.city, env("CRQ_CITY"));
	copy(crq.state, sizeof crq.state, env("CRQ_STATE"));
	copy(crq.postalCode, sizeof crq.postalCode, env("CRQ_ZIP"));
	const char *country = env("CRQ_COUNTRY", false);
	copy(crq.country, sizeof crq.country, *country ? country : "USA");
	copy(crq.emailAddress, sizeof crq.emailAddress, env("CRQ_EMAIL"));
	copy(crq.password, sizeof crq.password, env("TQSL_KEY_PASSWORD"));
	crq.dxccEntity = atoi(env("CRQ_DXCC"));
	if (tqsl_initDate(&crq.qsoNotBefore, env("CRQ_NOT_BEFORE")))
		return fail("CRQ_NOT_BEFORE");
	const char *notAfter = env("CRQ_NOT_AFTER", false);
	if (*notAfter && tqsl_initDate(&crq.qsoNotAfter, notAfter))
		return fail("CRQ_NOT_AFTER");
	crq.signer = 0;
	crq.renew = 0;

	if (tqsl_createCertRequest(out, &crq, 0, 0))
		return fail("creating request");
	printf("request written: %s (call %s, provider %s / %s)\n", out, crq.callSign,
		crq.providerName, crq.providerUnit);
	return 0;
}

static int cmd_list() {
	tQSL_Cert *certs = nullptr;
	int ncerts = 0;
	int flags = TQSL_SELECT_CERT_WITHKEYS | TQSL_SELECT_CERT_EXPIRED | TQSL_SELECT_CERT_SUPERCEDED;
	if (tqsl_selectCertificates(&certs, &ncerts, 0, 0, 0, 0, flags))
		return fail("listing certificates");
	for (int i = 0; i < ncerts; i++) {
		char call[64] = "", nb[16] = "", na[16] = "", exp[16] = "";
		long serial = 0;
		int dxcc = 0, pending = 0, expired = 0, superceded = 0, keyonly = 0;
		tqsl_getCertificateKeyOnly(certs[i], &keyonly);
		tqsl_getCertificateCallSign(certs[i], call, sizeof call);
		tqsl_getCertificateDXCCEntity(certs[i], &dxcc);
		if (keyonly) {
			printf("%s\tdxcc=%d\tstatus=pending-request\n", call, dxcc);
			continue;
		}
		tQSL_Date d;
		if (!tqsl_getCertificateQSONotBeforeDate(certs[i], &d)) tqsl_convertDateToText(&d, nb, sizeof nb);
		if (!tqsl_getCertificateQSONotAfterDate(certs[i], &d)) tqsl_convertDateToText(&d, na, sizeof na);
		if (!tqsl_getCertificateNotAfterDate(certs[i], &d)) tqsl_convertDateToText(&d, exp, sizeof exp);
		tqsl_getCertificateSerial(certs[i], &serial);
		tqsl_isCertificateExpired(certs[i], &expired);
		tqsl_isCertificateSuperceded(certs[i], &superceded);
		(void)pending;
		printf("%s\tdxcc=%d\tserial=%ld\tqso_from=%s\tqso_to=%s\texpires=%s\tstatus=%s\n", call, dxcc, serial,
			nb, na, exp, expired ? "expired" : superceded ? "superseded" : "active");
	}
	tqsl_freeCertificateList(certs, ncerts);
	return 0;
}

static int cmd_export(const char *out, const char *call) {
	tQSL_Cert *certs = nullptr;
	int ncerts = 0;
	if (tqsl_selectCertificates(&certs, &ncerts, call, 0, 0, 0, 0))
		return fail("listing certificates");
	if (ncerts < 1) {
		fprintf(stderr, "tqsl-crq: no active certificate to export\n");
		return 1;
	}
	if (tqsl_beginSigning(certs[0], const_cast<char *>(env("TQSL_KEY_PASSWORD")), 0, 0))
		return fail("unlocking private key");
	if (tqsl_exportPKCS12File(certs[0], out, env("P12_PASSWORD")))
		return fail("exporting PKCS#12");
	tqsl_endSigning(certs[0]);
	tqsl_freeCertificateList(certs, ncerts);
	printf("exported: %s\n", out);
	return 0;
}

static int import_cb(int type, const char *message, void *user_certs) {
	// a user certificate installed, or there already
	if (user_certs && TQSL_CERT_CB_CALL_TYPE(type) == TQSL_CERT_CB_RESULT &&
		TQSL_CERT_CB_CERT_TYPE(type) == TQSL_CERT_CB_USER && !(type & TQSL_CERT_CB_ERROR))
		++*static_cast<int *>(user_certs);
	printf("%s: %s\n", type == TQSL_CERT_CB_RESULT ? "result" : "note", message ? message : "");
	return 0;
}

// A .tq6 may also carry a configuration, which tqsllib writes over config.xml. One that brings no certificate of the
// operator's must not: whatever config.xml held is put back.
static int import_tq6(const char *file) {
	std::string path = std::string(tQSL_BaseDir) + "/config.xml", before;
	bool had = false;
	if (FILE *f = fopen(path.c_str(), "rb")) {
		had = true;
		char buf[65536];
		size_t n;
		while ((n = fread(buf, 1, sizeof buf, f)) > 0) before.append(buf, n);
		bool bad = ferror(f);
		fclose(f);
		if (bad) {
			fprintf(stderr, "tqsl-crq: cannot read %s\n", path.c_str());
			return 1;
		}
	}
	int user_certs = 0;
	int rc = tqsl_importTQSLFile(file, import_cb, &user_certs);
	if (rc) fail("import");
	if (user_certs == 0) {
		if (had) {
			FILE *f = fopen(path.c_str(), "wb");
			bool ok = f && fwrite(before.data(), 1, before.size(), f) == before.size();
			if (f && fclose(f) != 0) ok = false;
			if (!ok) fprintf(stderr, "tqsl-crq: cannot put %s back\n", path.c_str());
		} else {
			remove(path.c_str());
		}
		if (!rc) fprintf(stderr, "tqsl-crq: import: no certificate of yours in the file\n");
		return 1;
	}
	return rc ? 1 : 0;
}

static int cmd_import(const char *file) {
	std::string f = file;
	bool p12 = f.size() > 4 && (f.substr(f.size() - 4) == ".p12" || f.substr(f.size() - 4) == ".P12");
	if (p12) {
		if (tqsl_importPKCS12File(file, env("P12_PASSWORD"), env("TQSL_KEY_PASSWORD"), 0, import_cb, 0))
			return fail("import");
	} else if (import_tq6(file)) {
		return 1;
	}
	printf("imported: %s\n", file);
	return 0;
}

static int cmd_sign(const char *in, const char *out, const char *locname, const char *call) {
	tQSL_Location loc = 0;
	if (tqsl_getStationLocation(&loc, locname))
		return fail("station location"), 6;
	tQSL_Cert *certs = nullptr;
	int ncerts = 0;
	if (tqsl_selectCertificates(&certs, &ncerts, call, 0, 0, 0, 0) || ncerts < 1) {
		fprintf(stderr, "tqsl-crq: no active certificate for %s\n", call);
		return 5;
	}
	tQSL_Converter conv = 0;
	if (tqsl_beginADIFConverter(&conv, in, certs, ncerts, loc))
		return fail("reading the log"), 6;
	// This server keeps its own record of what went to LoTW, and LoTW ignores a QSO it already has, so TQSL's
	// local duplicate database is not consulted (and never committed).
	tqsl_setConverterAllowDuplicates(conv, 1);
	tqsl_setConverterAppName(conv, "w1giv");
	std::string gabbi;
	int signedn = 0, skipped = 0;
	bool unlocked = false;
	for (;;) {
		const char *cp;
		while ((cp = tqsl_getConverterGABBI(conv)) != nullptr) {
			if (strstr(cp, "tCONTACT")) ++signedn;
			gabbi += cp;
			gabbi += "\n";
		}
		if (tQSL_Error == TQSL_SIGNINIT_ERROR && !unlocked) {
			tQSL_Cert cert;
			if (tqsl_getConverterCert(conv, &cert)) return fail("certificate"), 5;
			if (tqsl_beginSigning(cert, const_cast<char *>(env("TQSL_KEY_PASSWORD")), 0, 0)) {
				int rc = tQSL_Error == TQSL_PASSWORD_ERROR ? 15 : 5;
				fail("unlocking private key");
				return rc;
			}
			unlocked = true;
			continue;
		}
		if (tQSL_Error == TQSL_NO_ERROR) break;  // end of log
		if (tQSL_Error == TQSL_NEW_UPLOAD_DB) { tqsl_getErrorString(); continue; }
		std::string why = tQSL_Error == TQSL_DATE_OUT_OF_RANGE ? "outside the certificate's QSO dates" : tqsl_getErrorString();
		int line = 0;
		tqsl_getConverterLine(conv, &line);
		const char *text = tqsl_getConverterRecordText(conv);
		std::string rec = text ? text : "";
		for (char &c : rec) if (c == '\n') c = ' ';
		fprintf(stderr, "skipped line %d: %s | %s\n", line, why.c_str(), rec.c_str());
		tqsl_getErrorString();  // clear
		++skipped;
		if (skipped > 10000) break;
	}
	tqsl_converterRollBack(conv);
	tqsl_endConverter(&conv);
	tqsl_endStationLocationCapture(&loc);
	tqsl_freeCertificateList(certs, ncerts);
	printf("signed=%d skipped=%d\n", signedn, skipped);
	if (signedn == 0) return 8;
	FILE *f = fopen(out, "wb");
	bool written = f && fwrite(gabbi.data(), 1, gabbi.size(), f) == gabbi.size();
	// a full disk often says so only here
	if (f && fclose(f) != 0) written = false;
	if (!written) {
		remove(out);
		fprintf(stderr, "tqsl-crq: cannot write %s\n", out);
		return 7;
	}
	return skipped ? 9 : 0;
}

// The files read here come from outside: one that unpacks to gigabytes ends this process, not the machine.
static void limit_memory() {
#ifndef __APPLE__
	const rlim_t most = static_cast<rlim_t>(1) << 30;
	struct rlimit r;
	if (getrlimit(RLIMIT_AS, &r) == 0 && (r.rlim_cur == RLIM_INFINITY || r.rlim_cur > most)) {
		r.rlim_cur = most;
		setrlimit(RLIMIT_AS, &r);
	}
#endif
}

int main(int argc, char **argv) {
	limit_memory();
	if (tqsl_init())
		return fail("tqsl_init");
	std::string cmd = argc > 1 ? argv[1] : "";
	if (cmd == "request" && argc == 3) return cmd_request(argv[2]);
	if (cmd == "list" && argc == 2) return cmd_list();
	if (cmd == "export" && (argc == 3 || argc == 4)) return cmd_export(argv[2], argc == 4 ? argv[3] : nullptr);
	if (cmd == "import" && argc == 3) return cmd_import(argv[2]);
	if (cmd == "sign" && argc == 6) return cmd_sign(argv[2], argv[3], argv[4], argv[5]);
	fprintf(stderr, "usage: tqsl-crq request <out.tq5> | list | export <out.p12> [call] | import <file> | sign <in.adi> <out.tq8> <location> <call>\n");
	return 2;
}
