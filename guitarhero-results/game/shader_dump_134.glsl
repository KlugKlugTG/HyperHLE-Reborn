precision highp int;
//EntryPoint avatarPS
#define avatarPS main
#define ALPHA_TESTING 1
#define LIGHTING 1
#define LIGHTMAPPING 1
#define NEWSPAPER 0
#define SILHOUETTE 0
#define MIPBIAS 0
// Avatar Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

#if !SILHOUETTE

uniform highp sampler2D _diffuseTexture;
#if MIPBIAS
uniform float _mipBias;
#endif
#if LIGHTING && LIGHTMAPPING
uniform highp sampler2D _lightTexture;
#endif
#if NEWSPAPER
uniform vec4 _newspaperFactor;
#endif

#else
uniform vec4 _silhouetteColor;
#endif

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

#if !SILHOUETTE
varying vec2 v_DiffuseTexCoord;
#if LIGHTING
#if LIGHTMAPPING
varying vec2 v_LightmapTexCoord;
#else
varying highp vec4 v_Color;
#endif
#endif
#endif

///////////////////////////////////////////////
// Pixel Shader
///////////////////////////////////////////////

void main()
{
#if !SILHOUETTE

#if MIPBIAS
	highp vec4 shadedPixel = texture2DLod(_diffuseTexture, v_DiffuseTexCoord, _mipBias);
#else
	highp vec4 shadedPixel = texture2D(_diffuseTexture, v_DiffuseTexCoord);
#endif

#if ALPHA_TESTING
	if (shadedPixel.w < 0.5)
	{
		discard;
	}
#endif

#if LIGHTING
#if LIGHTMAPPING
	shadedPixel *= texture2D(_lightTexture, v_LightmapTexCoord);
#else
	shadedPixel *= v_Color;
#endif
#endif

#if NEWSPAPER
	vec3 p = max(shadedPixel.xyz - vec3(0.5), vec3(0.0));
	vec3 f = max(_newspaperFactor.xyz - vec3(0.5), vec3(0.0));
	float d = 4.0 * dot(p, f);
	shadedPixel = vec4(d, d, d, shadedPixel.w);
#endif

	gl_FragColor = shadedPixel;
	
#else

	gl_FragColor = _silhouetteColor;

#endif
}