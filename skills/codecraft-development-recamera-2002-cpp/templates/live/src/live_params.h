/* Runtime-tunable parameters shared by the demo and the control listener.
 *
 * The control plane is intentionally textual so the device does not need a
 * JSON library: "RCC1 SET seq=12 confidence=0.60 nms=0.45 max_det=20".
 *
 * Declaration model: the demo must declare every parameter it actually reads.
 * Only declared keys are advertised in HELLO and accepted by the control
 * plane; a SET for anything else is answered with ok=0 and ignored=<key>.
 * That keeps the host UI honest: a slider exists only when the demo can
 * react to it, instead of showing controls that ack success and change
 * nothing.
 *
 *     recamera_live::params().declare("confidence");
 *     recamera_live::params().declare("show_boxes");
 *     recamera_live::params().declare(
 *         "fall_drop", recamera_live::ParamSpec::number(0.05, 0.6, 0.05, "0.2",
 *                                                      "Hip drop"));
 *
 * Built-in keys (confidence, nms, max_det, lane_thr, roi_top, min_lane_px,
 * lane_ema, max_lane_pts, show_roi, show_lanes, show_boxes) resolve to their
 * built-in spec when the spec argument is left empty. Custom keys need an
 * explicit type/range. Keys must match [a-z][a-z0-9_]* (the control line is
 * whitespace-separated ASCII). Declare before start() so the first HELLO is
 * exact; declaring later takes effect on the next HELLO (<= hello_interval_ms).
 *
 * "force_idr" is a transport-internal key: always accepted, never advertised.
 */
#pragma once

#include <atomic>
#include <map>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

namespace recamera_live {

/* UI spec for one parameter. An empty ``type`` means "use the built-in spec
 * for a known key"; that form is what declare("confidence") passes. */
struct ParamSpec {
    std::string type;            // number | integer | boolean | string | enum
    bool has_range = false;      // emit min/max/step for number/integer
    double min = 0.0;
    double max = 0.0;
    double step = 0.0;
    std::string def;             // default as text ("0.5", "true", "left")
    std::string label;           // optional UI label
    std::vector<std::string> values; // enum choices

    static ParamSpec number(double min, double max, double step, const std::string& def,
                            const std::string& label = std::string()) {
        ParamSpec spec;
        spec.type = "number";
        spec.has_range = true;
        spec.min = min;
        spec.max = max;
        spec.step = step;
        spec.def = def;
        spec.label = label;
        return spec;
    }

    static ParamSpec integer(int min, int max, int step, int def,
                             const std::string& label = std::string()) {
        ParamSpec spec;
        spec.type = "integer";
        spec.has_range = true;
        spec.min = min;
        spec.max = max;
        spec.step = step;
        spec.def = std::to_string(def);
        spec.label = label;
        return spec;
    }

    static ParamSpec boolean(bool def, const std::string& label = std::string()) {
        ParamSpec spec;
        spec.type = "boolean";
        spec.def = def ? "true" : "false";
        spec.label = label;
        return spec;
    }

    static ParamSpec text(const std::string& def, const std::string& label = std::string()) {
        ParamSpec spec;
        spec.type = "string";
        spec.def = def;
        spec.label = label;
        return spec;
    }

    static ParamSpec enumeration(std::vector<std::string> values, const std::string& def,
                                 const std::string& label = std::string()) {
        ParamSpec spec;
        spec.type = "enum";
        spec.values = std::move(values);
        spec.def = def;
        spec.label = label;
        return spec;
    }
};

struct Params {
    std::atomic<float> confidence{0.60f};
    std::atomic<float> nms{0.45f};
    std::atomic<int> max_det{20};
    std::atomic<bool> force_idr{false};

    /* Lane/overlay built-ins. Declare the ones your demo reads. */
    std::atomic<float> lane_thr{0.55f};
    std::atomic<float> roi_top{0.45f};
    std::atomic<int> min_lane_px{150};
    std::atomic<float> lane_ema{0.60f};
    std::atomic<int> max_lane_pts{40};
    std::atomic<bool> show_roi{true};
    std::atomic<bool> show_lanes{true};
    std::atomic<bool> show_boxes{true};

    std::atomic<unsigned> version{0};

    /* Declare one parameter this demo reads. Returns false for a non-built-in
     * key without an explicit spec. Safe to call before start(); repeated
     * declarations are ignored. */
    bool declare(const std::string& key, const ParamSpec& spec = ParamSpec());
    bool is_declared(const std::string& key) const;
    bool declared_spec(const std::string& key, ParamSpec* out) const;
    std::vector<std::pair<std::string, ParamSpec>> declared_snapshot() const;
    void clear_declarations();

    /* Migration escape hatch: advertise/accept every built-in key even if the
     * demo did not declare it (the pre-declaration behaviour). Config::
     * advertise_all_builtin calls this from start(). */
    void declare_all_builtins();

    /* Restore declared custom-key defaults into the extras table. Called by
     * start() after clear_extras(); declare() also seeds immediately. */
    void seed_declared_defaults();

    /* Apply one key=value pair. Returns true when the key is declared and the
     * value is valid for its spec; appends the key to ``applied`` on success.
     * Undeclared keys are rejected (the control plane reports them ignored). */
    bool apply(const std::string& key, const std::string& value, std::string* applied);

    bool get_number(const std::string& key, float* out) const;
    bool get_bool(const std::string& key, bool* out) const;
    bool get_text(const std::string& key, std::string* out) const;
    std::map<std::string, std::string> extras_snapshot() const;
    void clear_extras();

    /* Consume a pending "force an IDR" request. */
    bool take_force_idr() { return force_idr.exchange(false); }

private:
    mutable std::mutex extras_mutex_;
    std::map<std::string, std::string> extras_;
    mutable std::mutex decl_mutex_;
    std::vector<std::pair<std::string, ParamSpec>> declared_;
};

} // namespace recamera_live