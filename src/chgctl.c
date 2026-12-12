#include <linux/module.h>
#include <linux/kernel.h>
#include <linux/types.h>
#include <linux/string.h>
#include <linux/list.h>
#include <linux/kprobes.h>
#include <linux/uaccess.h>
#include <linux/atomic.h>
#include <linux/proc_fs.h>
#include <linux/seq_file.h>
#include <linux/jiffies.h>
#include <linux/spinlock.h>
#define DRVNAME "chgctl"
#define VMOD_CORE_BASE  0x180
#define PSP_STATUS      0
#define PSP_CYCLE_COUNT 7
#define PSP_CTRL_LIMIT  33
#define PSP_TEMP        51
#define PSP_CHARGE_FULL    24
#define PSP_CHARGE_COUNTER 28
#define PSP_CAPACITY       46
#define PSP_VOLTAGE_NOW    8
#define BQ_MOD      "bq28z610"
#define BQ_FG_GET   0x56f8
static const u32 BQ_FG_GET_SIG[4] = {
	0xd503233f, 0xd10103ff, 0xf800865e, 0xa9017bfd
};
#define BAT_MOD     "mt6375_battery"
#define BAT_PSY_GET 0x2d14
static const u32 BAT_PSY_GET_SIG[4] = {
	0xd503233f, 0xd10183ff, 0xf800865e, 0xa9017bfd
};
#define FW_MOD      "mtk_charger_framework"
#define FW_PARSE_STEP 0x197cc
static const u32 FW_PARSE_STEP_SIG[4] = {
	0xd503233f, 0xd10103ff, 0xf800865e, 0xa9017bfd
};
#define FW_PLUG_IN  0xf060
#define PDM_MON_RET 0x2938
static const u32 PDM_MON_RET_SIG[4] = {
	0xb9433668, 0x5280002a, 0x39455a69, 0x910003e2
};
static const u32 FW_PLUG_IN_SIG[4] = {
	0xd503233f, 0xd10183ff, 0xf800865e, 0xa9027bfd
};
#define PDM_MOD     "pd_cp_manager"
#define PDM_TAPER   0x1f8
#define PDM_PINFO_PTR 0x6008
static const u32 PDM_TAPER_SIG[4] = {
	0xd503233f, 0xf800865e, 0xa9bb7bfd, 0xa90167fa
};
#define PDM_FCC_STR 0x11c0
static const u32 PDM_FCC_SIG[3] = { 0x3947a368, 0x5282d509, 0x6b09001f };
#define PDM_TUNE_STR 0x25ac
static const u32 PDM_TUNE_SIG[3] = { 0xb9427e69, 0x5280028a, 0x1b0a2508 };
#define PDM_SWCV_A 0x10a4
#define PDM_SWCV_B 0x20ec
static const u32 PDM_SWCV_A_SIG[2] = { 0x528001a0, 0xb9022f68 };
static const u32 PDM_SWCV_B_SIG[2] = { 0x39489269, 0xb9022e68 };
#define MC_STEP_TBL   0x7d0
#define STEP_N        6
#define STEP_ENT      12
#define STEP_VAL_OFF  8
#define STEP_FLAT_DEF 17300
static int temp_mode;
static int temp_cap = 420;
static int temp_floor;
static int temp_fixed = 300;
static int charge_only;
static int fake_cycle = -1;
static int flatten_step;
static int force_fcc;
static int thermal_ignore;
static int pdm_taper_off;
static int pdm_fcc_force;
static int pdm_tune_boost = 1;
static int fcc_eff;
static DEFINE_SPINLOCK(fcc_lock);
static int pdm_fcc_target;
static int pdm_swcv_guard;
static int pdm_swcv_max = 4450;
static int verbose;
static int allow_21v;
static atomic_t n_21v = ATOMIC_INIT(0);
static unsigned long last_adj;
static int tg_last_e;
static int tg_delta;
static DEFINE_SPINLOCK(temp_lock);
enum {
	TG_FLOOR_MA     = 4000,  /* 实测超温地板：4A，略低于单步爬升 5000，永远留恢复余量 */
	TG_FLOOR_PRED_MA = 6000, /* 预测触发（尚未实测超温）的提前压制地板 */
	TG_STEP_MS      = 4000,
	TG_PRED_MS      = 12000,
	TG_TTL_MS       = 10000,
	TG_RATE_MIN_MS  = 4000,
	TG_STALE_MS     = 8000,
	TG_PAUSE_E      = 8,
	TG_HARD_E       = 10,
	TG_KP           = 200,
	TG_KI           = 8,
	TG_KI_SHED      = 3,
	TG_KI_FLOOR     = 250,
	TG_SLEW_MA      = 1000,
	TG_SLEW_REG_DN  = 500,
	TG_SLEW_DOWN    = 3000,
	TG_IMAX_MA      = 12000,
	TG_HARD_T       = 12,
	TG_PRED_GATE    = 3,
	TG_OUT_BAND     = 200,
	TG_BOOST_MAX_MA = 5000,  /* boost 放大后的绝对步长上限 */
	TG_UNREST_MS    = 20000, /* 采样中断超此时长，视为调节器失能 */
};
static int tg_rate;
static int tg_rate_prev;
static int tg_pred;
static int tg_margin;
static int tg_integral;
static int tg_rate_temp;
static unsigned long tg_rate_jiffies;
static unsigned long tg_sample;
static int tg_last_raw;
static unsigned long tg_flat_jiffies;
static int tg_skip_rate;
static int tg_last_out_ma;
static int tg_last_target;
static bool tg_pred_oor;
static void tg_reset_locked(void)
{
	WRITE_ONCE(fcc_eff, 0);
	last_adj = 0;
	tg_last_e = 0;
	tg_delta = 0;
	tg_rate = 0;
	tg_rate_prev = 0;
	tg_pred = 0;
	tg_margin = 0;
	tg_integral = 0;
	tg_rate_temp = 0;
	tg_rate_jiffies = 0;
	tg_sample = 0;
	tg_last_raw = -10000;
	tg_flat_jiffies = 0;
	tg_skip_rate = 0;
	tg_last_out_ma = 0;
	tg_last_target = 0;
	tg_pred_oor = false;
}
static int set_fcc_param(const char *val, const struct kernel_param *kp)
{
	int v, ret;
	unsigned long flags;
	struct kernel_param tmp = *kp;
	tmp.arg = &v;
	ret = param_ops_int.set(val, &tmp);
	if (ret)
		return ret;
	if (kp->arg == &pdm_fcc_force) {
		if (v < 0 || v > 30000)
			return -EINVAL;
	} else if (v != 0 && (v < 350 || v > 550)) {
		return -EINVAL;
	}
	spin_lock_irqsave(&fcc_lock, flags);
	if (*(int *)kp->arg != v) {
		WRITE_ONCE(*(int *)kp->arg, v);
		tg_reset_locked();
	}
	spin_unlock_irqrestore(&fcc_lock, flags);
	return 0;
}
static int set_temp_bound(const char *val, const struct kernel_param *kp)
{
	int v, ret, cap, floor;
	unsigned long flags;
	struct kernel_param tmp = *kp;
	tmp.arg = &v;
	ret = param_ops_int.set(val, &tmp);
	if (ret)
		return ret;
	if (v < 0 || v > 1000)
		return -EINVAL;
	spin_lock_irqsave(&temp_lock, flags);
	cap = kp->arg == &temp_cap ? v : temp_cap;
	floor = kp->arg == &temp_floor ? v : temp_floor;
	if (cap && floor && floor > cap)
		ret = -EINVAL;
	else
		WRITE_ONCE(*(int *)kp->arg, v);
	spin_unlock_irqrestore(&temp_lock, flags);
	return ret;
}
static int clamp_temp(int t)
{
	unsigned long flags;
	spin_lock_irqsave(&temp_lock, flags);
	if (temp_cap > 0 && t > temp_cap)
		t = temp_cap;
	if (temp_floor > 0 && t < temp_floor)
		t = temp_floor;
	spin_unlock_irqrestore(&temp_lock, flags);
	return t;
}
static const struct kernel_param_ops fcc_param_ops = {
	.set = set_fcc_param, .get = param_get_int,
};
static const struct kernel_param_ops temp_bound_ops = {
	.set = set_temp_bound, .get = param_get_int,
};
module_param(temp_mode, int, 0644);
MODULE_PARM_DESC(temp_mode, "0=off 1=clamp(raw,cap/floor) 2=fixed");
module_param_cb(temp_cap, &temp_bound_ops, &temp_cap, 0644);
MODULE_PARM_DESC(temp_cap, "clamp ceiling in 0.1 degC");
module_param_cb(temp_floor, &temp_bound_ops, &temp_floor, 0644);
MODULE_PARM_DESC(temp_floor, "clamp floor in 0.1 degC, 0=disabled");
module_param(temp_fixed, int, 0644);
MODULE_PARM_DESC(temp_fixed, "fixed-mode report value in 0.1 degC");
module_param(charge_only, int, 0644);
MODULE_PARM_DESC(charge_only, "1=apply temp fake only while charging (plug out restores real)");
module_param(fake_cycle, int, 0644);
MODULE_PARM_DESC(fake_cycle, "fake battery cycle count, -1=off");
module_param(flatten_step, int, 0644);
MODULE_PARM_DESC(flatten_step, "1=flatten step_chg table to max FCC");
module_param(force_fcc, int, 0644);
MODULE_PARM_DESC(force_fcc, "override flatten FCC in mA (0=table max, 22000=CCC)");
module_param(pdm_swcv_max, int, 0644);
MODULE_PARM_DESC(pdm_swcv_max, "sw_cv clamp target in mV (4450=stock FV, 4500=extended CC)");
module_param(pdm_swcv_guard, int, 0644);
MODULE_PARM_DESC(pdm_swcv_guard, "1=block temp-induced sw_cv downshift (17-14A sawtooth fix)");
module_param_cb(pdm_fcc_target, &fcc_param_ops, &pdm_fcc_target, 0644);
MODULE_PARM_DESC(pdm_fcc_target, "temp target 0.1C, 0=off (adaptive fcc loop)");
module_param(pdm_tune_boost, int, 0644);
MODULE_PARM_DESC(pdm_tune_boost, "PDM soft-start step multiplier (1=stock, 2-8=fast ramp)");
module_param_cb(pdm_fcc_force, &fcc_param_ops, &pdm_fcc_force, 0644);
MODULE_PARM_DESC(pdm_fcc_force, "force PDM target_fcc in mA (0=off, 22000=CCC max, below 900 degenerates hysteresis)");
static int ov_guard;
static int ov_w0;
module_param(ov_guard, int, 0644);
module_param(ov_w0, int, 0644);
MODULE_PARM_DESC(ov_guard, "1=enable PDM monitor alarm-line rewrite (kills ov false-exit)");
MODULE_PARM_DESC(ov_w0, "PDM monitor FV vote rewrite mV (0=off, 4480 -> alarm line 4500)");
module_param(pdm_taper_off, int, 0644);
MODULE_PARM_DESC(pdm_taper_off, "1=disable pd_cp_manager taper reduce (hold max direct-charge current)");
module_param(thermal_ignore, int, 0644);
MODULE_PARM_DESC(thermal_ignore, "1=ignore userspace thermal charge_control_limit");
module_param(verbose, int, 0644);
module_param(allow_21v, int, 0644);
MODULE_PARM_DESC(allow_21v, "1=unlock 21V APDO handshake (rewrite pinfo max_vbus 20000->21000 on plug-in)");
MODULE_PARM_DESC(verbose, "log first calls / every 4096th");
static atomic64_t raw_fg   = ATOMIC64_INIT(LONG_MIN);
static atomic64_t raw_bat  = ATOMIC64_INIT(LONG_MIN);
static atomic64_t raw_cyc  = ATOMIC64_INIT(LONG_MIN);
static atomic64_t last_out = ATOMIC64_INIT(LONG_MIN);
static atomic_t n_fg_calls, n_bat_calls, n_temp_rw, n_cycle_rw, n_thermal_rw, n_obs;
static atomic_t n_plug, n_parse;
static atomic_t chg_state = ATOMIC_INIT(-1);
static unsigned long bq_base, bat_base, fw_base, pdm_base;
static struct kretprobe rp_fg, rp_bat, rp_parse;
static struct kprobe kp_plug, kp_taper, kp_fcc, kp_tune, kp_swcv_a, kp_swcv_b, kp_fvov;
static int plug_armed;
static int taper_armed;
static int fcc_armed;
static int tune_armed;
static int swcv_armed;
static int fvov_armed;
static unsigned long info_ptr;
static int step_saved_valid;
static int flatten_applied;
static int flatten_force_applied;
static int step_orig[STEP_N];
static int step_now[STEP_N];
static int sanity_logged;
static DEFINE_SPINLOCK(step_lock);
static unsigned int parse_active;
struct parse_ctx { bool tracked; };
static int krd(void *dst, unsigned long src, size_t n)
{
	return copy_from_kernel_nofault(dst, (const void *)src, n);
}
static int sig_eq(const u32 *a, const u32 *b, unsigned int nw)
{
	unsigned int i;
	for (i = 0; i < nw; i++)
		if (a[i] != b[i])
			return 0;
	return 1;
}
static int check_sig(unsigned long base, unsigned long off,
		     const u32 *sig, unsigned int nw)
{
	u32 w[8];
	if (nw > 8)
		return -EINVAL;
	if (krd(w, base + off, nw * 4))
		return -EFAULT;
	return sig_eq(w, sig, nw) ? 0 : -EILSEQ;
}
static int find_vmod(const char *want, unsigned long *base)
{
	struct module *m;
	list_for_each_entry(m, &THIS_MODULE->list, list) {
		char nm[MODULE_NAME_LEN];
		unsigned long b;
		if (krd(nm, (unsigned long)m->name, sizeof(nm)))
			continue;
		nm[sizeof(nm) - 1] = '\0';
		if (strcmp(nm, want))
			continue;
		if (krd(&b, (unsigned long)m + VMOD_CORE_BASE, sizeof(b)))
			return -EFAULT;
		if ((b & 0xfffUL) || b < 0xffffff8000000000UL ||
		    b > 0xfffffffffffff000UL)
			return -ERANGE;
		*base = b;
		return 0;
	}
	return -ENOENT;
}
static int read_step_table(int v[STEP_N])
{
	int lo[STEP_N], hi[STEP_N];
	int i, asc = 0, valsane = 0;
	if (!info_ptr)
		return -ENODEV;
	for (i = 0; i < STEP_N; i++) {
		unsigned long e = info_ptr + MC_STEP_TBL + i * STEP_ENT;
		if (krd(&lo[i], e, 4) || krd(&hi[i], e + 4, 4) ||
		    krd(&v[i], e + STEP_VAL_OFF, 4))
			return -EFAULT;
	}
	memcpy(step_now, v, sizeof(step_now));
	for (i = 0; i < STEP_N; i++) {
		if (v[i] >= 100 && v[i] <= 30000)
			valsane++;
	}
	for (i = 0; i + 1 < STEP_N; i++) {
		if (lo[i] < lo[i + 1])
			asc++;
	}
	if (valsane < STEP_N - 1 || asc < STEP_N - 2) {
		if (!sanity_logged) {
			sanity_logged = 1;
			pr_err(DRVNAME ": step table sanity failed (vals=%d asc=%d) refuse\n",
			       valsane, asc);
		}
		return -EILSEQ;
	}
	sanity_logged = 0;
	return 0;
}
static void do_flatten(int force)
{
	int v[STEP_N];
	int i, target;
	if (force != 0 && (force < 100 || force > 30000))
		return;
	if (read_step_table(v))
		return;
	if (!step_saved_valid) {
		memcpy(step_orig, v, sizeof(step_orig));
		step_saved_valid = 1;
	}
	target = force > 0 ? force : STEP_FLAT_DEF;
	if (target <= 0 || target > 30000) {
		pr_err(DRVNAME ": flatten target=%d invalid\n", target);
		return;
	}
	for (i = 0; i < STEP_N; i++) {
		unsigned long a = info_ptr + MC_STEP_TBL + i * STEP_ENT + STEP_VAL_OFF;
		if (v[i] != target)
			*(volatile int *)a = target;
		step_now[i] = target;
	}
	flatten_force_applied = force;
	flatten_applied = 1;
	pr_info(DRVNAME ": step table flattened: [%d,%d,%d,%d,%d,%d] -> [%d,%d,%d,%d,%d,%d] (target=%d)\n",
		step_orig[0], step_orig[1], step_orig[2], step_orig[3],
		step_orig[4], step_orig[5],
		target, target, target, target, target, target, target);
}
static void do_restore(void)
{
	int i;
	if (!step_saved_valid || !info_ptr)
		return;
	for (i = 0; i < STEP_N; i++) {
		unsigned long a = info_ptr + MC_STEP_TBL + i * STEP_ENT + STEP_VAL_OFF;
		*(volatile int *)a = step_orig[i];
		step_now[i] = step_orig[i];
	}
	flatten_applied = 0;
	pr_info(DRVNAME ": step table restored\n");
}
static int wait_logged;
static void sync_flatten_locked(void)
{
	int want = READ_ONCE(flatten_step) ? 1 : 0;
	int force = READ_ONCE(force_fcc);
	if (parse_active)
		return;
	if (want == flatten_applied &&
	    (!want || force == flatten_force_applied))
		return;
	if (want && !info_ptr) {
		if (!wait_logged) {
			wait_logged = 1;
			pr_info(DRVNAME ": flatten requested, waiting for info capture (plug in charger)\n");
		}
		return;
	}
	if (want)
		do_flatten(force);
	else
		do_restore();
}
static void sync_flatten(void)
{
	unsigned long flags;
	spin_lock_irqsave(&step_lock, flags);
	sync_flatten_locked();
	spin_unlock_irqrestore(&step_lock, flags);
}
static void capture_info_locked(unsigned long p)
{
	if (info_ptr)
		return;
	if (p < 0xffffff8000000000UL || p > 0xfffffffffffff000UL || (p & 0x7))
		return;
	info_ptr = p;
	pr_info(DRVNAME ": captured mtk_charger info=0x%lx\n", info_ptr);
}
static void try_capture_info(unsigned long p)
{
	unsigned long flags;
	spin_lock_irqsave(&step_lock, flags);
	capture_info_locked(p);
	spin_unlock_irqrestore(&step_lock, flags);
}
struct ent {
	unsigned long valp;
	u32 prop;
};
static void fcc_adjust(int t)
{
	unsigned long flags, now;
	int cap, target, eff, band, floor_ma;
	bool force_out = false;

	spin_lock_irqsave(&fcc_lock, flags);
	cap = READ_ONCE(pdm_fcc_force);
	target = READ_ONCE(pdm_fcc_target);
	eff = READ_ONCE(fcc_eff);
	now = jiffies;
	if (cap < 1 || cap > 30000 || target < 350 || target > 550 ||
	    t < -400 || t > 1000) {
		tg_reset_locked();
		spin_unlock_irqrestore(&fcc_lock, flags);
		return;
	}
	if (tg_last_target != target) {
		tg_rate = 0;
		tg_rate_prev = 0;
		tg_pred = 0;
		tg_integral = 0;
		tg_margin = 0;
		tg_last_e = 0;
		tg_last_out_ma = 0;
		tg_sample = 0;
		tg_rate_jiffies = 0;
		tg_last_raw = -10000;
		tg_flat_jiffies = 0;
		tg_skip_rate = 0;
		tg_last_target = target;
	}
	floor_ma = min(TG_FLOOR_MA, cap);
	band = min(TG_OUT_BAND, (cap - floor_ma) / 2);
	tg_pred_oor = tg_sample &&
	    time_after(now, tg_sample + msecs_to_jiffies(TG_UNREST_MS));
	if (tg_pred_oor) {
		tg_rate = 0;
		tg_rate_prev = 0;
		tg_skip_rate = 0;
	}
	if (t != tg_last_raw) {
		if (tg_last_raw != -10000 && tg_flat_jiffies &&
		    (long)(now - tg_flat_jiffies) >= (long)msecs_to_jiffies(TG_STALE_MS))
			tg_skip_rate = 1;
		tg_flat_jiffies = now;
		tg_last_raw = t;
	}
	if (!tg_sample) {
		tg_rate_temp = t;
		tg_rate_jiffies = now;
	} else if ((long)(now - tg_rate_jiffies) >= (long)msecs_to_jiffies(TG_RATE_MIN_MS)) {
		int dt_ms = jiffies_to_msecs(now - tg_rate_jiffies);
		int rate = dt_ms > 0 ? (t - tg_rate_temp) * 1000 / dt_ms : 0;
		if (tg_skip_rate) {
			rate = 0;
			tg_skip_rate = 0;
		}
		tg_rate_prev = tg_rate;
		tg_rate = rate > 0 ? min(rate, 20) : 0;
		tg_rate_temp = t;
		tg_rate_jiffies = now;
	}
	tg_sample = now;
	if (last_adj && time_before(now, last_adj + msecs_to_jiffies(TG_STEP_MS)))
		goto out_locked;
	last_adj = now;
	{
		int avg_rate = (tg_rate + tg_rate_prev) / 2;
		tg_pred = avg_rate > 0 ? t + avg_rate * (TG_PRED_MS / 1000) : t;
	}
	tg_margin = target - max(t, tg_pred);
	if (t >= target + TG_PAUSE_E ||
	    (tg_pred >= target + TG_HARD_E && t >= target - TG_PRED_GATE)) {
		int floor = (t >= target + TG_PAUSE_E) ? min(TG_FLOOR_MA, cap)
						       : min(TG_FLOOR_PRED_MA, cap);
		if (eff < floor) {
			eff += TG_SLEW_MA;
			if (eff > floor)
				eff = floor;
		} else if (eff > floor) {
			eff -= TG_SLEW_DOWN;
			if (eff < floor)
				eff = floor;
		}
		tg_integral = 0;
		tg_delta = 0;
		force_out = true;
	} else {
		int e = tg_margin;
		long out;
		out = (long)TG_KP * e + tg_integral;
		if (e >= 0 && eff > 0 && eff <= floor_ma &&
		    out < floor_ma + band)
			tg_integral += TG_KI_FLOOR;
		else if ((e > 0 && out < cap) || (e < 0 && out > floor_ma))
			tg_integral += (long)TG_KI * e * (e < 0 ? TG_KI_SHED : 1);
		if (tg_integral > TG_IMAX_MA)
			tg_integral = TG_IMAX_MA;
		if (tg_integral < 0)
			tg_integral = 0;
		out = (long)TG_KP * e + tg_integral;
		if (out < floor_ma)
			out = floor_ma;
		if (out > cap)
			out = cap;
		if (eff <= 0) {
			eff = out;
			tg_delta = 0;
		} else {
			long next = out;
			if (next > eff + TG_SLEW_MA)
				next = eff + TG_SLEW_MA;
			if (next < eff - TG_SLEW_REG_DN)
				next = eff - TG_SLEW_REG_DN;
			tg_delta = (int)(next - eff);
			eff = next;
		}
	}
	tg_last_e = tg_margin;
	if (force_out || tg_last_out_ma == 0) {
		tg_last_out_ma = eff;
	} else {
		int diff = eff - tg_last_out_ma;
		if (diff < 0)
			diff = -diff;
		if (diff >= band) {
			tg_last_out_ma = eff;
		} else {
			eff = tg_last_out_ma;
			tg_delta = 0;
		}
	}
out_locked:
	WRITE_ONCE(fcc_eff, eff);
	spin_unlock_irqrestore(&fcc_lock, flags);
}
static void apply_policy(struct ent *d, struct pt_regs *regs, bool is_fg)
{
	int v, out;
	if ((int)regs_return_value(regs) != 0)
		return;
	if (!d->valp)
		return;
	if (d->prop == PSP_STATUS) {
		int st;
		if (!krd(&st, d->valp, 4))
			atomic_set(&chg_state, (st == 1 || st == 4) ? 1 : 0);
		return;
	}
	if (d->prop == PSP_CTRL_LIMIT && thermal_ignore) {
		int lv;
		if (!krd(&lv, d->valp, 4) && lv != 0) {
			*(volatile int *)d->valp = 0;
			atomic_inc(&n_thermal_rw);
		}
		return;
	}
	if (d->prop == PSP_TEMP) {
		bool want_fake = (temp_mode == 1 || temp_mode == 2);
		if (krd(&v, d->valp, 4))
			return;
		if (is_fg)
			atomic64_set(&raw_fg, v);
		else
			atomic64_set(&raw_bat, v);
		if (is_fg)
			fcc_adjust(v);
		if (want_fake && charge_only && atomic_read(&chg_state) != 1)
			want_fake = false;
		out = v;
		if (want_fake) {
			if (temp_mode == 1) {
				out = clamp_temp(out);
			} else if (temp_mode == 2) {
				out = temp_fixed;
			}
		}
		if (out != v) {
			*(volatile int *)d->valp = out;
			atomic_inc(&n_temp_rw);
		}
		atomic64_set(&last_out, out);
		if (verbose) {
			int n = atomic_inc_return(&n_obs);
			if (n <= 12 || (n % 4096) == 0)
				pr_info(DRVNAME "[%s] TEMP raw=%d out=%d\n",
					is_fg ? "bms" : "battery", v, out);
		}
		sync_flatten();
		return;
	}
	if (d->prop == PSP_CYCLE_COUNT) {
		int old;
		if (krd(&old, d->valp, 4))
			return;
		if (is_fg)
			atomic64_set(&raw_cyc, old);
		if (fake_cycle < 0)
			return;
		if (old != fake_cycle) {
			*(volatile int *)d->valp = fake_cycle;
			atomic_inc(&n_cycle_rw);
		}
		if (verbose) {
			int n = atomic_inc_return(&n_obs);
			if (n <= 12 || (n % 4096) == 0)
				pr_info(DRVNAME "[%s] CYCLE raw=%d out=%d\n",
					is_fg ? "bms" : "battery", old, fake_cycle);
		}
	}
}
static int fg_entry(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	struct ent *d = (struct ent *)ri->data;
	d->prop = (u32)regs->regs[1];
	d->valp = regs->regs[2];
	return 0;
}
static int fg_ret(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	atomic_inc(&n_fg_calls);
	apply_policy((struct ent *)ri->data, regs, true);
	return 0;
}
static int bat_entry(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	struct ent *d = (struct ent *)ri->data;
	d->prop = (u32)regs->regs[1];
	d->valp = regs->regs[2];
	return 0;
}
static int bat_ret(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	atomic_inc(&n_bat_calls);
	apply_policy((struct ent *)ri->data, regs, false);
	return 0;
}
static int parse_entry(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	struct parse_ctx *ctx = (struct parse_ctx *)ri->data;
	unsigned long flags;
	spin_lock_irqsave(&step_lock, flags);
	capture_info_locked(regs->regs[0]);
	ctx->tracked = info_ptr && info_ptr == regs->regs[0];
	if (ctx->tracked) {
		if (!parse_active) {
			if (flatten_applied)
				do_restore();
			step_saved_valid = 0;
			flatten_applied = 0;
		}
		parse_active++;
	}
	spin_unlock_irqrestore(&step_lock, flags);
	return 0;
}
static int parse_ret(struct kretprobe_instance *ri, struct pt_regs *regs)
{
	struct parse_ctx *ctx = (struct parse_ctx *)ri->data;
	unsigned long flags;
	atomic_inc(&n_parse);
	spin_lock_irqsave(&step_lock, flags);
	if (ctx->tracked && parse_active) {
		parse_active--;
		if (!parse_active && (int)regs_return_value(regs) == 0)
			sync_flatten_locked();
	}
	spin_unlock_irqrestore(&step_lock, flags);
	return 0;
}
static int plug_in_entry(struct kprobe *kp, struct pt_regs *regs)
{
	unsigned long flags;
	atomic_inc(&n_plug);
	try_capture_info(regs->regs[0]);
	spin_lock_irqsave(&fcc_lock, flags);
	tg_reset_locked();
	spin_unlock_irqrestore(&fcc_lock, flags);
	if (flatten_step)
		sync_flatten();
	if (pdm_base) {
		unsigned long pp = 0;
		u32 w[16];

		if (!krd(&pp, pdm_base + PDM_PINFO_PTR, sizeof(pp)) && pp) {
			if (!krd(w, pp + 0x190, sizeof(w))) {
				pr_info(DRVNAME ": pinfo dump: "
					"190:%u 194:%u 198:%u 19c:%u 1a0:%u 1a4:%u 1a8:%u 1ac:%u "
					"1b0:%u 1b4:%u 1b8:%u 1bc:%u 1c0:%u 1c4:%u 1c8:%u 1cc:%u\n",
					w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7],
					w[8], w[9], w[10], w[11], w[12], w[13], w[14], w[15]);
			}
			if (allow_21v && w[8] >= 19000 && w[8] < 21000) {
				u32 nv = 21000;

				*(volatile u32 *)(pp + 0x1b0) = nv;
				atomic_inc(&n_21v);
				pr_info(DRVNAME ": max_vbus %u -> 21000 (21v handshake unlock)\n", w[8]);
			}
		}
	}
	return 0;
}
static atomic_t n_taper;
static atomic_t n_fv_ov;
static int taper_entry(struct kprobe *kp, struct pt_regs *regs)
{
	if (pdm_taper_off) {
		regs->regs[0] = 0;
		atomic_inc(&n_taper);
	}
	return 0;
}
static atomic_t n_fcc_force;
static int pdmfcc_entry(struct kprobe *kp, struct pt_regs *regs)
{
	int v = (int)regs->regs[8];
	int cap, eff, target;
	unsigned long flags;
	spin_lock_irqsave(&fcc_lock, flags);
	cap = pdm_fcc_force;
	eff = fcc_eff;
	target = pdm_fcc_target;
	if (cap < 1 || cap > 30000)
		goto out;
	if (target > 0 && (target < 350 || target > 550))
		goto out;
	if (target > 0) {
		if (eff > 0 && (!tg_sample ||
		    time_after(jiffies, tg_sample + msecs_to_jiffies(TG_UNREST_MS))))
			/* 调节器失能：退回地板而非 0.5A 停机 */
			eff = min(TG_FLOOR_MA, cap);
		eff = min(eff, cap);
		if (eff > 0 && v > eff) {
			regs->regs[8] = eff;
			atomic_inc(&n_fcc_force);
		}
	} else if (v < cap) {
		regs->regs[8] = cap;
		atomic_inc(&n_fcc_force);
	}
out:
	spin_unlock_irqrestore(&fcc_lock, flags);
	return 0;
}
static atomic_t n_tune_boost;
static int pdmtune_entry(struct kprobe *kp, struct pt_regs *regs)
{
	int boost = READ_ONCE(pdm_tune_boost);
	int v = (int)(long)regs->regs[8];
	int cur = (int)(long)regs->regs[9];
	s64 delta = (s64)v - cur;
	s64 next;
	if (boost < 1 || boost > 8 || boost == 1)
		return 0;
	if (delta > 0 && delta < 5000) {
		s64 amp = delta * boost;
		if (amp > TG_BOOST_MAX_MA)
			amp = TG_BOOST_MAX_MA;
		next = (s64)cur + amp;
		if (next < 0 || next > INT_MAX)
			return 0;
		regs->regs[8] = (unsigned long)next;
		atomic_inc(&n_tune_boost);
	}
	return 0;
}
static int swcv_entry(struct kprobe *kp, struct pt_regs *regs)
{
	if (pdm_swcv_guard) {
		int v = (int)(long)regs->regs[8];
		int pin = READ_ONCE(pdm_swcv_max);
		if (pin < 4200 || pin > 4500)
			pin = 4450;
		if (v > 0 && v != pin)
			regs->regs[8] = pin;
	}
	return 0;
}
static int fv_ov_entry(struct kprobe *kp, struct pt_regs *regs)
{
	int w0 = (int)regs->regs[0];
	int new_w0 = READ_ONCE(ov_w0);
	if (ov_guard && new_w0 > 0 && w0 >= 4000 && w0 <= 4600 && w0 != new_w0) {
		regs->regs[0] = (unsigned long)(long)new_w0;
		atomic_inc(&n_fv_ov);
	}
	return 0;
}
static int arm_kretprobe(struct kretprobe *rp, unsigned long addr,
			 kretprobe_handler_t entry, kretprobe_handler_t ret,
			 size_t dsize)
{
	rp->kp.addr = (kprobe_opcode_t *)addr;
	rp->entry_handler = entry;
	rp->handler = ret;
	rp->data_size = dsize;
	rp->maxactive = 64;
	return register_kretprobe(rp);
}
static int chg_show(struct seq_file *s, void *v)
{
	long rf = atomic64_read(&raw_fg);
	long rb = atomic64_read(&raw_bat);
	long ro = atomic64_read(&last_out);
	seq_printf(s, "modules:\n");
	seq_printf(s, "  %s base=0x%lx fg_get_property=0x%lx\n",
		   BQ_MOD, bq_base, bq_base + BQ_FG_GET);
	seq_printf(s, "  %s base=0x%lx battery_psy_get_property=0x%lx\n",
		   BAT_MOD, bat_base, bat_base + BAT_PSY_GET);
	seq_printf(s, "  %s base=0x%lx parse_step=0x%lx plug_in=0x%lx\n",
		   FW_MOD, fw_base, fw_base + FW_PARSE_STEP, fw_base + FW_PLUG_IN);
	seq_printf(s, "  %s base=0x%lx pdm_taper=0x%lx\n",
		   PDM_MOD, pdm_base, pdm_base + PDM_TAPER);
	seq_printf(s, "policy:\n");
	seq_printf(s, "  temp_mode=%d temp_cap=%d temp_floor=%d temp_fixed=%d charge_only=%d\n",
		   temp_mode, temp_cap, temp_floor, temp_fixed, charge_only);
	seq_printf(s, "  charger_state=%d\n", atomic_read(&chg_state));
	seq_printf(s, "  fake_cycle=%d flatten_step=%d force_fcc=%d pdm_taper_off=%d thermal_ignore=%d verbose=%d pdm_fcc_force=%d fcc_hook=%d pdm_tune_boost=%d fcc_eff=%d fcc_target=%d swcv_guard=%d swcv_max=%d ov_guard=%d ov_w0=%d ov_hook=%d\n",
		   fake_cycle, flatten_step, force_fcc, pdm_taper_off, thermal_ignore, verbose,
		   pdm_fcc_force, fcc_armed, pdm_tune_boost, READ_ONCE(fcc_eff), pdm_fcc_target, pdm_swcv_guard, pdm_swcv_max, ov_guard, READ_ONCE(ov_w0), fvov_armed);
	seq_printf(s, "stats:\n");
	seq_printf(s, "  calls_bms=%d calls_battery=%d plug=%d parse=%d\n",
		   atomic_read(&n_fg_calls), atomic_read(&n_bat_calls),
		   atomic_read(&n_plug), atomic_read(&n_parse));
	seq_printf(s, "thermal: eff=%d e=%d i=%d pred=%d slew=%d sample_ms=%u e_last=%d tgt=%d fresh=%d\n",
		   READ_ONCE(fcc_eff), tg_margin, tg_integral,
		   tg_pred, tg_delta,
		   tg_sample ? (unsigned)jiffies_to_msecs(jiffies - tg_sample) : 999999,
		   tg_last_e, tg_last_target,
		   tg_pred_oor ? 0 : 1);
	seq_printf(s, "  temp_rewrites=%d cycle_rewrites=%d thermal_ignored=%d observed=%d taper_nulled=%d fcc_forced=%d tune_boosted=%d ov_rewrites=%d\n",
		   atomic_read(&n_temp_rw), atomic_read(&n_cycle_rw),
		   atomic_read(&n_thermal_rw), atomic_read(&n_obs), atomic_read(&n_taper), atomic_read(&n_fcc_force), atomic_read(&n_tune_boost), atomic_read(&n_fv_ov));
	seq_printf(s, "step_charge:\n");
	seq_printf(s, "  info=0x%lx captured=%s applied=%d saved=%d\n",
		   info_ptr, info_ptr ? "yes" : "no(wait-plugin)",
		   flatten_applied, step_saved_valid);
	seq_printf(s, "  table=%d,%d,%d,%d,%d,%d\n",
		   step_now[0], step_now[1], step_now[2],
		   step_now[3], step_now[4], step_now[5]);
	seq_printf(s, "  orig=%d,%d,%d,%d,%d,%d\n",
		   step_orig[0], step_orig[1], step_orig[2],
		   step_orig[3], step_orig[4], step_orig[5]);
	if (rf != LONG_MIN) {
		if (rb != LONG_MIN)
			seq_printf(s, "raw_temp bms=%d battery=%d\n", (int)rf, (int)rb);
		else
			seq_printf(s, "raw_temp bms=%d battery=n/a\n", (int)rf);
	}
	{
		long rc = atomic64_read(&raw_cyc);
		if (rc != LONG_MIN)
			seq_printf(s, "raw_cycle=%d\n", (int)rc);
	}
	if (ro != LONG_MIN)
		seq_printf(s, "last_out=%d\n", (int)ro);
	return 0;
}
static int chg_open(struct inode *inode, struct file *file)
{
	return single_open(file, chg_show, NULL);
}
static const struct proc_ops chg_fops = {
	.proc_open	= chg_open,
	.proc_read	= seq_read,
	.proc_lseek	= seq_lseek,
	.proc_release	= single_release,
};
static int __init chgctl_init(void)
{
	int ret;
	ret = find_vmod(BQ_MOD, &bq_base);
	if (ret) {
		pr_err(DRVNAME ": module %s not found (%d)\n", BQ_MOD, ret);
		return ret;
	}
	ret = check_sig(bq_base, BQ_FG_GET, BQ_FG_GET_SIG, 4);
	if (ret) {
		pr_err(DRVNAME ": fg_get_property sig mismatch\n");
		return ret;
	}
	ret = find_vmod(BAT_MOD, &bat_base);
	if (ret) {
		pr_err(DRVNAME ": module %s not found (%d)\n", BAT_MOD, ret);
		return ret;
	}
	ret = check_sig(bat_base, BAT_PSY_GET, BAT_PSY_GET_SIG, 4);
	if (ret) {
		pr_err(DRVNAME ": battery_psy_get_property sig mismatch\n");
		return ret;
	}
	ret = find_vmod(FW_MOD, &fw_base);
	if (ret) {
		pr_err(DRVNAME ": module %s not found (%d)\n", FW_MOD, ret);
		return ret;
	}
	ret = check_sig(fw_base, FW_PARSE_STEP, FW_PARSE_STEP_SIG, 4);
	if (ret) {
		pr_err(DRVNAME ": parse_step_charge_config sig mismatch\n");
		return ret;
	}
	ret = check_sig(fw_base, FW_PLUG_IN, FW_PLUG_IN_SIG, 4);
	if (ret) {
		pr_err(DRVNAME ": mtk_charger_plug_in sig mismatch\n");
		return ret;
	}
	ret = arm_kretprobe(&rp_fg, bq_base + BQ_FG_GET, fg_entry, fg_ret,
			    sizeof(struct ent));
	if (ret) {
		pr_err(DRVNAME ": register fg kretprobe failed (%d)\n", ret);
		return ret;
	}
	ret = arm_kretprobe(&rp_bat, bat_base + BAT_PSY_GET, bat_entry, bat_ret,
			    sizeof(struct ent));
	if (ret) {
		unregister_kretprobe(&rp_fg);
		pr_err(DRVNAME ": register battery kretprobe failed (%d)\n", ret);
		return ret;
	}
	ret = arm_kretprobe(&rp_parse, fw_base + FW_PARSE_STEP,
			    parse_entry, parse_ret, sizeof(struct parse_ctx));
	if (ret) {
		unregister_kretprobe(&rp_fg);
		unregister_kretprobe(&rp_bat);
		pr_err(DRVNAME ": register parse kretprobe failed (%d)\n", ret);
		return ret;
	}
	kp_plug.symbol_name = NULL;
	kp_plug.addr = (kprobe_opcode_t *)(fw_base + FW_PLUG_IN);
	kp_plug.pre_handler = plug_in_entry;
	ret = register_kprobe(&kp_plug);
	if (ret) {
		pr_err(DRVNAME ": register plug_in kprobe failed (%d)\n", ret);
	} else {
		plug_armed = 1;
	}
	ret = find_vmod(PDM_MOD, &pdm_base);
	if (ret) {
		pr_err(DRVNAME ": module %s not found (%d)\n", PDM_MOD, ret);
		pdm_base = 0;
	} else {
		ret = check_sig(pdm_base, PDM_TAPER, PDM_TAPER_SIG, 4);
		if (ret) {
			pr_err(DRVNAME ": pdm_taper sig mismatch (optional hook disabled, fcc/tune/swcv unaffected)\n");
		} else {
			kp_taper.symbol_name = NULL;
			kp_taper.addr = (kprobe_opcode_t *)(pdm_base + PDM_TAPER);
			kp_taper.pre_handler = taper_entry;
			ret = register_kprobe(&kp_taper);
			if (ret)
				pr_err(DRVNAME ": register pdm_taper kprobe failed (%d)\n", ret);
			else
				taper_armed = 1;
		}
	}
	if (pdm_base) {
		ret = check_sig(pdm_base, 0x11a4, PDM_FCC_SIG, 3);
		if (ret) {
			pr_err(DRVNAME ": pdm_fcc sig mismatch\n");
		} else {
			kp_fcc.symbol_name = NULL;
			kp_fcc.addr = (kprobe_opcode_t *)(pdm_base + PDM_FCC_STR);
			kp_fcc.pre_handler = pdmfcc_entry;
			ret = register_kprobe(&kp_fcc);
			if (ret)
				pr_err(DRVNAME ": register pdm_fcc kprobe failed (%d)\n", ret);
			else
				fcc_armed = 1;
		}
	}
	if (pdm_base) {
		ret = check_sig(pdm_base, 0x25a0, PDM_TUNE_SIG, 3);
		if (ret) {
			pr_err(DRVNAME ": pdm_tune sig mismatch\n");
		} else {
			kp_tune.symbol_name = NULL;
			kp_tune.addr = (kprobe_opcode_t *)(pdm_base + PDM_TUNE_STR);
			kp_tune.pre_handler = pdmtune_entry;
			ret = register_kprobe(&kp_tune);
			if (ret)
				pr_err(DRVNAME ": register pdm_tune kprobe failed (%d)\n", ret);
			else
				tune_armed = 1;
		}
	}
	if (pdm_base) {
		if (!check_sig(pdm_base, 0x10a0, PDM_SWCV_A_SIG, 2) &&
		    !check_sig(pdm_base, 0x20e8, PDM_SWCV_B_SIG, 2)) {
			kp_swcv_a.symbol_name = NULL;
			kp_swcv_a.addr = (kprobe_opcode_t *)(pdm_base + PDM_SWCV_A);
			kp_swcv_a.pre_handler = swcv_entry;
			kp_swcv_b.symbol_name = NULL;
			kp_swcv_b.addr = (kprobe_opcode_t *)(pdm_base + PDM_SWCV_B);
			kp_swcv_b.pre_handler = swcv_entry;
			ret = register_kprobe(&kp_swcv_a);
			if (!ret) {
				ret = register_kprobe(&kp_swcv_b);
				if (!ret) {
					swcv_armed = 1;
				} else {
					unregister_kprobe(&kp_swcv_a);
					pr_err(DRVNAME ": register swcv-b failed (%d)\n", ret);
				}
			} else {
				pr_err(DRVNAME ": register swcv-a failed (%d)\n", ret);
			}
		} else {
			pr_err(DRVNAME ": swcv sig mismatch\n");
		}
	}
	kp_fvov.addr = (kprobe_opcode_t *)(pdm_base + PDM_MON_RET);
	kp_fvov.pre_handler = fv_ov_entry;
	ret = check_sig(pdm_base, PDM_MON_RET, PDM_MON_RET_SIG, 4);
	if (!ret) {
		ret = register_kprobe(&kp_fvov);
		fvov_armed = !ret;
		if (!fvov_armed)
			pr_err(DRVNAME ": register fv-ov hook failed (%d)\n", ret);
	} else {
		pr_err(DRVNAME ": fv-ov sig mismatch\n");
	}
		pr_err(DRVNAME ": register fv-vote hook failed (%d)\n", ret);
	if (!proc_create(DRVNAME, 0444, NULL, &chg_fops)) {
		if (taper_armed)
			unregister_kprobe(&kp_taper);
		if (fvov_armed)
			unregister_kprobe(&kp_fvov);
		if (plug_armed)
			unregister_kprobe(&kp_plug);
		if (fcc_armed)
			unregister_kprobe(&kp_fcc);
		if (tune_armed)
			unregister_kprobe(&kp_tune);
		if (swcv_armed) {
			unregister_kprobe(&kp_swcv_a);
			unregister_kprobe(&kp_swcv_b);
		}
		unregister_kretprobe(&rp_fg);
		unregister_kretprobe(&rp_bat);
		unregister_kretprobe(&rp_parse);
		pr_err(DRVNAME ": proc_create failed\n");
		return -ENOMEM;
	}
	pr_info(DRVNAME ": v2 armed (observe mode). bq=0x%lx bat=0x%lx fw=0x%lx pdm=0x%lx\n",
		bq_base, bat_base, fw_base, pdm_base);
	return 0;
}
static void __exit chgctl_exit(void)
{
	remove_proc_entry(DRVNAME, NULL);
	if (taper_armed)
		unregister_kprobe(&kp_taper);
	if (plug_armed)
		unregister_kprobe(&kp_plug);
	if (fcc_armed)
		unregister_kprobe(&kp_fcc);
	if (tune_armed)
		unregister_kprobe(&kp_tune);
	if (swcv_armed) {
		unregister_kprobe(&kp_swcv_a);
		unregister_kprobe(&kp_swcv_b);
	}
	if (fvov_armed)
		unregister_kprobe(&kp_fvov);
	unregister_kretprobe(&rp_parse);
	unregister_kretprobe(&rp_bat);
	unregister_kretprobe(&rp_fg);
	if (flatten_applied)
		do_restore();
	pr_info(DRVNAME ": disarmed. calls bms=%d bat=%d plug=%d parse=%d\n",
		atomic_read(&n_fg_calls), atomic_read(&n_bat_calls),
		atomic_read(&n_plug), atomic_read(&n_parse));
}
module_init(chgctl_init);
module_exit(chgctl_exit);
MODULE_LICENSE("GPL");
MODULE_AUTHOR("eta");
MODULE_DESCRIPTION("Redmi K60U charging control: temp wall unlock / step table flatten / cycle fake");
