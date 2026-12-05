precision highp int;
//EntryPoint venuePS
#define venuePS main
#define ALPHA_TESTING 1
#define DIFFUSE_MAPPING 1
#define LIGHT_MAPPING 1
#define NEWSPAPER 1
#define SILHOUETTE 0
#define LIGHTING_OVERRIDE 0
// Venue Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

#if !SILHOUETTE

#if DIFFUSE_MAPPING
uniform highp sampler2D _diffuseTexture;
#endif
#if NEWSPAPER
uniform vec4 _newspaperFactor;
#endif

#else
uniform vec4 _silhouetteColor;
#endif

#if LIGHT_MAPPING && LIGHTING_OVERRIDE
uniform highp sampler2D _lightTexture;
#endif

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

#if DIFFUSE_MAPPING && !SILHOUETTE
varying vec2 v_DiffuseTexCoord;
#endif
#if LIGHT_MAPPING && LIGHTING_OVERRIDE
varying vec2 v_LightTexCoord;
#else
varying vec4 v_Color;
#endif

///////////////////////////////////////////////
// Pixel Shader
///////////////////////////////////////////////

void main()
{
#if !SILHOUETTE

#if DIFFUSE_MAPPING
	highp vec4 shadedPixel = texture2D(_diffuseTexture, v_DiffuseTexCoord);
#else
	highp vec4 shadedPixel = vec4(1,1,1,1);
#endif

#if ALPHA_TESTING
	if (shadedPixel.w < 0.5)
	{
		discard;
	}
#endif

#if LIGHT_MAPPING && LIGHTING_OVERRIDE
	shadedPixel *= texture2D(_lightTexture, v_LightTexCoord);
#else
	shadedPixel *= v_Color;
#endif

#if NEWSPAPER
	vec3 p = max(shadedPixel.xyz - vec3(0.5), vec3(0.0));
	vec3 f = max(_newspaperFactor.xyz - vec3(0.5), vec3(0.0));
	float d = 4.0 * dot(p, f);
	shadedPixel = vec4(d, d, d, shadedPixel.w);
#endif

	gl_FragColor = shadedPixel;

#else

#if LIGHT_MAPPING && LIGHTING_OVERRIDE
	gl_FragColor = _silhouetteColor * texture2D(_lightTexture, v_LightTexCoord);
#else
	gl_FragColor = _silhouetteColor * v_Color;
#endif

#endif
}